//! A page's first screen in one request.
//!
//! The document's own starter asks for the browser session together with every native read the page shows first. The
//! session is restored as `/auth/session` restores it; then each read goes through the same browser route as a signed-in
//! request with the credential just issued, so its authorization, snapshot and output checks are the native ones. The
//! answer is one line of JSON for the session, then one line for each read as soon as it is ready (a slow read does not
//! hold back the others), named by its position in the query.
use crate::middleware::requests::{ApiError, ApiResult};
use crate::registry::{Ctx, Registry};
use crate::sign_in::session_restore;
use crate::state::App;
use axum::body::Body;
use axum::extract::{ConnectInfo, State};
use axum::response::Response;
use axum::routing::{MethodFilter, MethodRouter, on};
use bytes::Bytes;
use futures::stream::{self, StreamExt};
use http::{HeaderMap, HeaderValue, Request, StatusCode, header};
use http_body_util::BodyExt;
use orch_api_contract::auth::{AuthLogin, AuthSessionOpen, AuthSessionOpenQuery};
use orch_api_contract::routes::Endpoint;
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, OnceLock};
use tokio::task::JoinSet;
use tower::ServiceExt;
use tracing::Instrument as _;
use tracing::instrument::WithSubscriber as _;

/// What of the page's own request its reads see as theirs: the device's time zone (the shell's read keeps it) and the
/// address in view (the server keeps the place a person was last in from it).
const CARRIED: [&str; 2] = ["x-orch-timezone", "x-orch-view"];

pub(super) fn mount(registry: &mut Registry) {
    let routes = registry.take_page_reads();
    // A sign-in that names reads is answered by the same code, with the session it has just made.
    registry.share_page_reads(routes.clone());
    registry.on_raw(AuthSessionOpen, move |ctx, query, _| {
        open(ctx, query, routes.clone())
    });
}

/// Where a page's reads come from and what of the page's own request they see as theirs.
struct Page {
    app: App,
    remote: Option<IpAddr>,
    carried: HeaderMap,
    opening: String,
    router: axum::Router,
}

impl Page {
    fn of(
        app: App,
        remote: Option<IpAddr>,
        headers: &HeaderMap,
        opening: String,
        router: axum::Router,
    ) -> Self {
        let mut carried = HeaderMap::new();
        for name in CARRIED {
            if let Some(value) = headers.get(name) {
                carried.insert(name, value.clone());
            }
        }
        Self {
            app,
            remote,
            carried,
            opening,
            router,
        }
    }

    /// The body of the opening: `first` (the session's line), then one line for each read as soon as it is ready. The
    /// reads see the session whose access token is `access`; without one nothing is read, since the page it opens is for
    /// somebody signed in.
    fn lines(self, first: Vec<u8>, access: Option<&str>, reads: Vec<String>) -> ApiResult<Body> {
        // Each read is a task of its own, so that the server's threads answer a page's reads at the same time; the set
        // ends the reads still running when the page stops listening.
        let mut parts = JoinSet::new();
        let mut positions = HashMap::new();
        if let Some(access) = access {
            let bearer =
                HeaderValue::from_str(&format!("Bearer {access}")).map_err(ApiError::internal)?;
            let opening = HeaderValue::from_str(&self.opening).map_err(ApiError::internal)?;
            for (index, path) in reads.into_iter().enumerate() {
                let mut headers = self.carried.clone();
                headers.insert(header::AUTHORIZATION, bearer.clone());
                headers.insert("x-orch-opening", opening.clone());
                let router = self.router.clone();
                let app = self.app.clone();
                let remote = self.remote;
                let task = parts.spawn(
                    async move {
                        // The part's cost is read as any request's is, and told on its line.
                        let started = std::time::Instant::now();
                        let (answer, cost, listed) =
                            orch_telemetry::cost::scope(read(router, app, &path, headers, remote))
                                .await;
                        let timing = cost.server_timing(started.elapsed())
                            + &orch_telemetry::cost::listed_metrics(&listed);
                        line(index, answer, Some(timing.as_str())).await
                    }
                    .in_current_span()
                    .with_current_subscriber(),
                );
                positions.insert(task.id(), index);
            }
        }
        let lines = stream::unfold((parts, positions), |(mut parts, positions)| async move {
            let answer = match parts.join_next_with_id().await? {
                Ok((_, answer)) => answer,
                // A read that ended without its answer is still the line of its position.
                Err(ended) => {
                    let index = positions.get(&ended.id()).copied().unwrap_or_default();
                    line(index, Err(ApiError::internal(ended)), None).await
                }
            };
            Some((Ok::<_, axum::Error>(answer), (parts, positions)))
        });
        Ok(Body::from_stream(
            stream::once(async move { Ok::<_, axum::Error>(Bytes::from(first)) }).chain(lines),
        ))
    }
}

/// The opening's answer: its lines, as lines of JSON that nobody keeps.
fn lined(reply: &mut Response) {
    reply.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/x-ndjson"),
    );
    reply
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
}

async fn open(ctx: Ctx, query: AuthSessionOpenQuery, router: axum::Router) -> ApiResult<Response> {
    let page = Page::of(
        ctx.app.clone(),
        ctx.remote,
        &ctx.headers,
        ctx.opening.to_string(),
        router,
    );
    let session = session_restore::restore(ctx).await?;
    let mut first = br#"{"session":"#.to_vec();
    serde_json::to_writer(&mut first, &session.body).map_err(ApiError::internal)?;
    first.extend_from_slice(b"}\n");
    // A browser without a session reads nothing: the page it opens is for somebody signed in.
    let access = session
        .body
        .as_ref()
        .map(|reader| reader.access_token.as_str());
    let mut reply = Response::new(page.lines(first, access, query.read)?);
    reply.headers_mut().extend(session.headers);
    lined(&mut reply);
    Ok(reply)
}

/// A sign-in route that goes on with the page's reads when its query names some: its own answer is the session's line,
/// and the reads follow as the page opening answers them, in the same response. A sign-in that does not succeed, and one
/// that names no reads, is answered as the route itself answers.
pub(crate) fn following(
    route: MethodRouter<App>,
    reads: Arc<OnceLock<axum::Router>>,
) -> MethodRouter<App> {
    on(
        MethodFilter::POST,
        move |State(app): State<App>, request: axum::extract::Request| {
            let route = route.clone();
            let reads = reads.clone();
            async move {
                let asked = crate::registry::read_query::<AuthSessionOpenQuery>(
                    &AuthLogin::ROUTE,
                    request.uri().query(),
                )
                .map(|query| query.read)
                .unwrap_or_default();
                let (parts, body) = request.into_parts();
                let page = reads.get().filter(|_| !asked.is_empty()).map(|router| {
                    Page::of(
                        app.clone(),
                        crate::registry::remote(&app, &parts),
                        &parts.headers,
                        orch_types::new_id().to_string(),
                        router.clone(),
                    )
                });
                let reply = route
                    .with_state(app)
                    .oneshot(Request::from_parts(parts, body))
                    .await
                    .unwrap_or_else(|never| match never {});
                match page {
                    Some(page) if reply.status() == StatusCode::OK => {
                        continued(reply, page, asked).await
                    }
                    _ => reply,
                }
            }
        },
    )
}

/// The successful sign-in `reply` as the opening's lines: the session it answered, then the reads.
async fn continued(reply: Response, page: Page, asked: Vec<String>) -> Response {
    let (mut head, body) = reply.into_parts();
    let bytes = match body.collect().await {
        Ok(collected) => collected.to_bytes(),
        Err(error) => {
            return ApiError::internal(error).into_response_for(&orch_types::new_id().to_string());
        }
    };
    let access = serde_json::from_slice::<serde_json::Value>(&bytes)
        .ok()
        .and_then(|session| Some(session.get("access_token")?.as_str()?.to_owned()));
    let Some(access) = access else {
        return Response::from_parts(head, Body::from(bytes));
    };
    // A line ends at its newline; the session's JSON has none but between its tokens.
    let mut first = br#"{"session":"#.to_vec();
    first.extend(bytes.iter().map(|byte| {
        if matches!(byte, b'\n' | b'\r') {
            b' '
        } else {
            *byte
        }
    }));
    first.extend_from_slice(b"}\n");
    match page.lines(first, Some(&access), asked) {
        Ok(lines) => {
            // Every header of the plain answer stays (the cookies, the request's identifier); its length does not.
            head.headers.remove(header::CONTENT_LENGTH);
            let mut reply = Response::from_parts(head, lines);
            lined(&mut reply);
            reply
        }
        Err(error) => error.into_response_for(&orch_types::new_id().to_string()),
    }
}

/// One read, through the browser's own route for it.
async fn read(
    router: axum::Router,
    app: App,
    path: &str,
    headers: HeaderMap,
    remote: Option<IpAddr>,
) -> ApiResult<Response> {
    if !path.starts_with('/') || path.starts_with("//") {
        return Err(refused());
    }
    let mut request = Request::get(path)
        .body(Body::empty())
        .map_err(|_| refused())?;
    request.extensions_mut().insert(app);
    *request.headers_mut() = headers;
    if let Some(ip) = remote {
        request
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::new(ip, 0)));
    }
    Ok(router
        .oneshot(request)
        .await
        .unwrap_or_else(|never| match never {}))
}

fn refused() -> ApiError {
    ApiError::invalid(
        "read",
        "a read is a path of the API below its base, with its query",
    )
}

/// The line of one read: its answer as the read gave it, or its refusal, and what the read cost the server as the
/// `Server-Timing` of its own answer would say it (`timing`), the browser's own tools showing it beside the others.
async fn line(index: usize, reply: ApiResult<Response>, timing: Option<&str>) -> Bytes {
    let mut out = format!(r#"{{"read":{index},"status":"#).into_bytes();
    match answered(reply).await {
        Ok((true, _, data)) => {
            out.extend_from_slice(br#""ready","data":"#);
            out.extend_from_slice(&data);
        }
        Ok((false, retry, problem)) => failed(&mut out, retry, &problem),
        Err(error) => {
            let (problem, retry) = error.into_parts_for(&orch_types::new_id().to_string());
            failed(
                &mut out,
                retry,
                &serde_json::to_vec(&problem).unwrap_or_else(|_| b"null".to_vec()),
            );
        }
    }
    if let Some(timing) = timing {
        out.extend_from_slice(br#","timing":"#);
        serde_json::to_writer(&mut out, timing).ok();
    }
    out.extend_from_slice(b"}\n");
    Bytes::from(out)
}

fn failed(out: &mut Vec<u8>, retry: Option<u64>, problem: &[u8]) {
    out.extend_from_slice(br#""failed","retry_after":"#);
    out.extend_from_slice(
        retry
            .map_or_else(|| "null".to_owned(), |seconds| seconds.to_string())
            .as_bytes(),
    );
    out.extend_from_slice(br#","problem":"#);
    out.extend_from_slice(problem);
}

/// Whether the read succeeded, its retry hint, and its JSON on one line. Only JSON reads are a page's first screen.
async fn answered(reply: ApiResult<Response>) -> ApiResult<(bool, Option<u64>, Vec<u8>)> {
    let response = reply?;
    let json = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value.starts_with("application/json") || value.starts_with("application/problem+json")
        });
    if !json {
        return Err(refused());
    }
    let retry = response
        .headers()
        .get(header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok()?.parse::<u64>().ok());
    let success = response.status().is_success();
    let mut data = response
        .into_body()
        .collect()
        .await
        .map_err(ApiError::internal)?
        .to_bytes()
        .to_vec();
    // A line ends at its newline. JSON keeps a newline only as space between its tokens, never inside a string.
    for byte in &mut data {
        if *byte == b'\n' || *byte == b'\r' {
            *byte = b' ';
        }
    }
    if data.iter().all(u8::is_ascii_whitespace) {
        data = b"null".to_vec();
    }
    Ok((success, retry, data))
}
