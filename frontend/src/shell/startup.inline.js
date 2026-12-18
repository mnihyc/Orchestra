/* The HTML starts these reads before its module graph occupies the connection pool. */
// eslint-disable-next-line @typescript-eslint/no-unused-expressions -- The HTML transform appends this function's invocation arguments.
(function (scope, plan) {
  if (scope.__orchStartupReads) return;
  scope.__orchStartupPlan = plan;
  var controller = new scope.AbortController();
  var stopped = false, sessionTaken = false;
  var session;
  var uuid = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
  var address = !scope.location.search && /^\/thread\/([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})\/?$/i.exec(scope.location.pathname);
  // A conversation's own first screen: its opening is always among its first reads, and the one the page waits for.
  var openingRead = address ? '/threads/' + address[1] + '/opening' : null;
  var isLogin = /^\/login\/?$/;
  // Every page but sign-in asks for its shell, and for the reads this device saw the same address ask for before its first
  // content last time (the application keeps that list: `api/openingPlan.ts`), in the one request that restores its session.
  var opened = scope.location.pathname + scope.location.search;
  // The code and styles that the same page needed before its content, in this release: fetched with the document.
  var keptFiles = [];
  var pageReads = !isLogin.test(scope.location.pathname) ? openingReads(opened) : null;
  // Signing in lands in the frame, on the page this device last saw there: that code follows the form's first paint.
  var landingFiles = [], afterLogin = null;
  if (isLogin.test(scope.location.pathname)) {
    var onward = new URL(scope.location.href).searchParams.get('redirect');
    openingReads(onward && /^\/(?!\/)/.test(onward) ? onward : '/');
    landingFiles = keptFiles; keptFiles = [];
    // What signing in is about to need, fetched behind everything else once the sign-in screen is here and the browser is idle:
    // the files this browser kept for the page it lands on, then the build's list (`plan.landing`, in the order of use).
    afterLogin = function () {
      var landing = plan.landing || { files: [], words: [] };
      preloadKept(landingFiles, true); preload(plan.common || [], true); preloadKept(landing.files, true);
      preloadKept(landing.words.map(function (part) { return 'assets/words/' + deviceLocale() + '-' + part + '.json'; }), true);
    };
  }
  function openingReads(at) {
    var reads = ['/me/bootstrap'], seen = null;
    if (openingRead && at === opened) reads.push(openingRead);
    try {
      var kept = JSON.parse(scope.localStorage.getItem('orch.openings') || 'null');
      if (at === opened && opened === '/') reads[0] = entranceRead(kept);
      seen = kept && kept.plans && Object.prototype.hasOwnProperty.call(kept.plans, at) ? kept.plans[at] : null;
      if (seen && Array.isArray(seen.reads)) {
        for (var each of seen.reads) if (typeof each === 'string' && /^\/[^/]/.test(each) && reads.indexOf(each) < 0) reads.push(each);
      }
      if (seen && Array.isArray(seen.files) && plan.application && seen.release === plan.application.file) {
        for (var file of seen.files) if (typeof file === 'string' && /^assets\/(?!.*\.\.)(?:[\w./-]+\.(?:js|css)|words\/[\w.-]+\.json)$/.test(file)) keptFiles.push(file);
      }
    } catch { /* A device without its storage opens with the shell alone. */ }
    if (!seen) reads.push.apply(reads, addressReads(at));
    return reads;
  }
  // The application's own address goes on to the place the person was last in. Unless this device remembers a place there
  // that is no conversation, its shell is asked as the landing (GET /me/landing): the shell with the first screen of that
  // conversation (this device's own, else the one the server keeps), in the same answer, as signing in asks it. The
  // application then asks the same read (`shell/bootstrap.ts`), and goes there without a read of the org or of the
  // conversation first. A place that is no conversation keeps the shell alone, and the reads this address kept.
  function entranceRead(kept) {
    var place = null;
    try {
      if (kept && typeof kept.user === 'string') place = JSON.parse(scope.localStorage.getItem('orch.' + kept.user + '.last-place') || 'null');
    } catch { place = null; }
    if (!place || typeof place !== 'object') return '/me/landing';
    var id = typeof place.node_id === 'string' && uuid.test(place.node_id)
      && typeof place.route === 'string' && place.route.replace(/\/$/, '') === '/thread/' + place.node_id ? place.node_id : null;
    return id ? '/me/landing?thread=' + id : '/me/bootstrap';
  }
  // What a page asks first when nothing is chosen yet, by its address alone: a device that kept nothing for the address (a new
  // browser) asks it with the document as a returning one asks its kept reads. The paths and queries are those of
  // `shell/pageFirstReads.ts` for a device without choices (the unit case `address-reads.test.ts` holds them equal); an
  // address with a query chooses its reads in the page.
  function addressReads(at) {
    if (at.indexOf('?') >= 0) return [];
    var list = /^\/resources\/(providers|agents|environments|hosts|machines|templates|mcp|mounts|skills|pools)\/?$/.exec(at);
    if (list) {
      var kind = { providers: 'provider', agents: 'agent', environments: 'environment', hosts: 'host', machines: 'machine', templates: 'template',
        mcp: 'mcp_server', mounts: 'mount', skills: 'skill', pools: 'pool' }[list[1]];
      return ['/everything?scope=mine&parent=resources&kinds=' + kind + '&resource_rows=true&resource_view=usable&sort=name&direction=asc&limit=50'].concat(kind === 'provider' || kind === 'agent' ? ['/harness-kinds'] : []);
    }
    var one = /^\/resources\/(providers|agents|environments|hosts|machines|templates)\/([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})\/?$/i.exec(at);
    if (one) return ['/' + one[1] + '/' + one[2] + (one[1] === 'environments' ? '/sync' : '')];
    return [];
  }
  var loginMeta;
  if (isLogin.test(scope.location.pathname)) {
    var policy = scope.document.querySelector('template[data-orch-login-meta]');
    if (policy) {
      try {
        var data = JSON.parse(policy.content.textContent);
        if (data && data.may_create_org === false && typeof data.needs_setup === 'boolean' && typeof data.local_login === 'boolean') loginMeta = data;
      } catch { /* An unavailable edge projection leaves the native metadata request in charge. */ }
      policy.remove();
    }
  }
  var pendingReads = new Map();
  var storagePath = '/api/v1/admin/storage';
  var isStoragePage = /^\/admin\/storage\/?$/;
  var storageController = isStoragePage.test(scope.location.pathname) ? new scope.AbortController() : null;
  var allowShell, settleFirst;
  var content = new Promise(function (resolve) { allowShell = resolve; });
  if (!address) allowShell();
  // The document's first content, whatever page it is: what is only beside a first screen (a summary) waits for it.
  var firstShown = new Promise(function (resolve) { settleFirst = resolve; });
  // A returning Home or inventory draws from its composed answer. Some sidebar reads (for example
  // the root settings) may never have started in the previous tab. Start the sidebar after content.
  var homePath = /^\/org\/[^/]+\/?$/;
  var inventoryPath = /^\/resources(?:\/[^/]+)?\/?$/;
  var openingPathname = scope.location.pathname;
  var finishNavigation;
  var navigationWait = pageReads && pageReads.length > 1 && (openingPathname === '/' || homePath.test(openingPathname) || inventoryPath.test(openingPathname))
    ? new Promise(function (resolve) { finishNavigation = resolve; }) : undefined;
  function releaseNavigation() {
    if (finishNavigation) { finishNavigation(); finishNavigation = undefined; }
    provider.afterNavigationContent = undefined;
  }
  var released = false, painted = false, dispatchReady = false, frameNeeded = false, releaseScripts;
  var scriptsReady = new Promise(function (resolve) { releaseScripts = resolve; });
  // The code and words of the screen at an address, as the build lists them for its first wave.
  function screenOf(path) {
    for (var page of plan.pages) {
      if (!new RegExp(page.pattern).test(path)) continue;
      var words = [];
      // The screen's own words, beyond the frame's: asked for with its code rather than once that code has run.
      if (!isLogin.test(path)) for (var part of page.words || []) words.push('assets/words/' + deviceLocale() + '-' + part + '.json');
      return { files: page.files.slice(), words: words };
    }
    return { files: [], words: [] };
  }
  var screen = screenOf(scope.location.pathname);
  var files = screen.files, pageWords = screen.words;
  // What the frame mounts as it first draws, and what this screen mounts beyond that (`plan.first`, `page.first`): the left bar, the frame's
  // services, a conversation's outline. Found only when the shell has drawn and their imports run, they are asked three round trips behind the
  // session's answer; asked with the first wave, after the screen's own code and words, they are in by then. A screen of no frame mounts none.
  function mountedOf(path) {
    var found = { files: [], words: [] }, parts = [plan.first];
    for (var page of plan.pages) if (new RegExp(page.pattern).test(path)) { parts.push(page.first); break; }
    for (var part of parts) {
      if (!part) continue;
      for (var file of part.files || []) if (found.files.indexOf(file) < 0) found.files.push(file);
      for (var name of part.words || []) {
        var words = 'assets/words/' + deviceLocale() + '-' + name + '.json';
        if (found.words.indexOf(words) < 0) found.words.push(words);
      }
    }
    return found;
  }
  var mounted = isLogin.test(scope.location.pathname) || (plan.plain || []).some(function (pattern) { return new RegExp(pattern).test(scope.location.pathname); })
    ? { files: [], words: [] } : mountedOf(scope.location.pathname);
  // The landing names the conversation the application's own address goes on to (`entranceRead`): that screen's code and
  // words are asked for as the answer comes, rather than once the application has run, gone there and found it needs them.
  function landOn(data) {
    var id = data && data.thread && data.thread.status === 'ready' ? data.thread_id : null;
    if (typeof id !== 'string' || !uuid.test(id)) return;
    var there = screenOf('/thread/' + id);
    if (multiplexed && !released) { files.push.apply(files, there.files); pageWords.push.apply(pageWords, there.words); return; }
    preload(there.files); preloadKept(there.words);
  }
  // The frame's words are the first the application draws with, in the language the device draws in until the person's own
  // is known (`lib/deviceAppearance.ts`): asked for as its code is (below), rather than once the application has run. The
  // sign-in page asks for its own words.
  var frameWords = plan.words && !isLogin.test(scope.location.pathname) ? ['assets/words/' + deviceLocale() + '-' + plan.words + '.json'] : [];
  var held = new Set();
  for (var link of scope.document.querySelectorAll('link[rel="modulepreload"]')) held.add(link.getAttribute('href'));
  // The screen's own code is asked for as the document's own scripts are: a browser holds back requests of low priority a
  // few at a time, and the last of the screen's files would come round trips later. Only what the sign-in form prepares for
  // after its paint (the frame and the page that signing in lands on) is asked for behind everything else.
  function preload(files, behind) {
    for (var file of files) {
      var href = '/' + file;
      if (held.has(href)) continue;
      held.add(href);
      var preload = scope.document.createElement('link');
      preload.rel = 'modulepreload'; preload.href = href; preload.crossOrigin = 'anonymous';
      if (behind) preload.fetchPriority = 'low';
      scope.document.head.appendChild(preload);
    }
  }
  function release(frame) {
    dispatchReady = true; frameNeeded = frameNeeded || frame;
    if (!painted) return;
    if (frameNeeded) preload(plan.common);
    if (released) return;
    released = true; preload(files); preloadKept(frameWords); preloadKept(pageWords); preloadMounted(); releaseScripts();
  }
  function preloadMounted() { preloadKept(mounted.files); preloadKept(mounted.words); }
  function read(path, options) {
    var sentAt = Date.now();
    return scope.fetch(path, Object.assign({ credentials: 'same-origin', signal: controller.signal, priority: 'high' }, options))
      .then(function (response) { return { response: response, sentAt: sentAt, receivedAt: Date.now() }; });
  }
  function leavePage() {
    if (storageController) storageController.abort();
    pendingReads.delete(storagePath);
  }
  function cancel() {
    stopped = true; controller.abort(); session = null;
    pendingReads.clear(); provider.contentShown(); provider.firstContent();
    release(false);
    if (scope.__orchStartupReads === provider) delete scope.__orchStartupReads;
  }
  function bind(request) {
    if (request.signal.aborted) cancel();
    else request.signal.addEventListener('abort', cancel, { once: true });
  }
  var provider = {
    afterNavigationContent: navigationWait,
    visit: function (path) {
      if (path !== openingPathname && !(openingPathname === '/' && homePath.test(path))) releaseNavigation();
      if (!isLogin.test(path)) loginMeta = undefined;
      if (!isStoragePage.test(path)) leavePage();
    },
    get hasLoginMeta() { return !!loginMeta && !stopped; },
    scriptsReady: scriptsReady,
    get sheetsReady() { return sheetsReady; },
    plain: (plan.plain || []).some(function (pattern) { return new RegExp(pattern).test(scope.location.pathname); }),
    application: plan.application,
    painted: function () {
      painted = true; if (dispatchReady) release(frameNeeded);
    },
    cancel: cancel,
    afterThreadContent: address ? content : undefined,
    contentShown: function () { provider.afterThreadContent = undefined; allowShell(); },
    openingAddress: opened,
    shellRead: pageReads ? pageReads[0] : undefined,
    afterFirstContent: firstShown,
    firstContent: function () { provider.afterFirstContent = undefined; settleFirst(); releaseNavigation(); },
    openingDone: function () {
      // What the first screen asked for has been asked; an answer nobody took is not kept for a later read.
      for (var [key, pending] of pendingReads) {
        if (pending.page && !pending.taken) { pending.controller.abort(); pendingReads.delete(key); }
      }
    },
    take: function (request) {
      if (stopped) return null;
      var url = new URL(request.url, scope.location.href);
      if (url.origin !== scope.location.origin) return null;
      if (!url.search && request.method === 'POST' && url.pathname === '/api/v1/auth/session' && !sessionTaken && request.headers.get('x-orch-csrf') === '1') {
        sessionTaken = true; bind(request);
        var result = session; session = null; return result;
      }
      if (!url.search && loginMeta && request.method === 'GET' && url.pathname === '/api/v1/meta' && !request.headers.has('authorization') && !request.signal.aborted) {
        var metadata = loginMeta; loginMeta = undefined;
        var now = Date.now();
        return Promise.resolve({ response: Response.json(metadata), sentAt: now, receivedAt: now });
      }
      var key = url.pathname + url.search;
      var pending = pendingReads.get(key);
      if (request.method !== 'GET' || !pending || pending.taken) return null;
      pending.taken = true;
      var abort = function () { pending.controller.abort(); };
      if (request.signal.aborted) abort();
      else request.signal.addEventListener('abort', abort, { once: true });
      return pending.answer.then(function (reply) {
        if (stopped || pending.controller.signal.aborted || !reply || request.headers.get('authorization') !== reply.authorization) { abort(); return null; }
        return { response: reply.response, sentAt: reply.sentAt, receivedAt: reply.receivedAt };
      }).finally(function () { pendingReads.delete(key); });
    }
  };
  scope.__orchStartupReads = provider;
  // The sign-in screen asks its landing in the answer of the sign-in itself, and reads that answer with this opening's reader (the
  // lines of `POST /auth/session/open`, which `POST /auth/login` answers in when its query names reads). The password goes from the
  // screen to the server; nothing of it is here. `read` is the landing this device would go to, and `user` the person whose last
  // place it names (`null` when the device kept none): the screen takes the answer only for that person.
  scope.__orchSignIn = {
    lines: pageLines,
    landing: function () {
      var kept;
      try { kept = JSON.parse(scope.localStorage.getItem('orch.openings') || 'null'); } catch { kept = null; }
      return { read: entranceRead(kept), user: kept && typeof kept.user === 'string' ? kept.user : null };
    }
  };
  // Kept apart from the provider, which goes when the session is settled: the sign-in screen asks this once it is here.
  scope.__orchSignInReady = function () {
    if (!afterLogin) return;
    var later = afterLogin; afterLogin = null;
    if (scope.requestIdleCallback) scope.requestIdleCallback(later, { timeout: 500 }); else if (scope.setTimeout) scope.setTimeout(later, 50);
  };
  if (scope.performance) scope.performance.mark('orch/start/html-session-asked');
  function project(receipt, body, problem, retry) {
    var headers = new Headers();
    for (var name of ['date', 'x-request-id', 'cache-control']) {
      var value = receipt.response.headers.get(name);
      if (value) headers.set(name, value);
    }
    if (problem) {
      headers.set('content-type', 'application/problem+json');
      if (body.request_id) headers.set('x-request-id', body.request_id);
      if (typeof retry === 'number') headers.set('retry-after', String(retry));
    }
    return { response: Response.json(body, { status: problem ? body.status : 200, headers: headers }), sentAt: receipt.sentAt, receivedAt: receipt.receivedAt };
  }
  // A page's answer is a line of JSON for the session, then one for each read as soon as it is ready, by its position.
  function pageLines(asked, count, firstRead) {
    var settleSession, failSession, settles = [], reads = [];
    for (var index = 0; index < count; index += 1) reads.push(new Promise(function (resolve) { settles.push(resolve); }));
    var answered = new Promise(function (resolve, reject) { settleSession = resolve; failSession = reject; });
    asked.then(function (receipt) {
      if (!receipt.response.ok || !receipt.response.body) { settleSession(receipt); return undefined; }
      // The browser records a body read through a stream reader as cancelled at its end, every byte having come (always with
      // the worker in charge of the page): its network record showed the page's one request as aborted on every opening. A
      // copy of the answer read whole keeps the request in the record until it completes; the lines are read as they come.
      receipt.response.clone().arrayBuffer().catch(function () { return undefined; });
      var reader = receipt.response.body.getReader(), decoder = new scope.TextDecoder(), rest = '';
      var line = function (text) {
        var part;
        try { part = JSON.parse(text); } catch { return; }
        if (part && Object.prototype.hasOwnProperty.call(part, 'session')) settleSession(project(receipt, part.session));
        else if (part && typeof part.read === 'number' && settles[part.read]) {
          if (part.read === 0 && part.status === 'ready' && /^\/me\/landing(?:\?|$)/.test(firstRead)) landOn(part.data);
          settles[part.read](part.status === 'ready' ? project(receipt, part.data) : project(receipt, part.problem, true, part.retry_after));
        }
      };
      var next = function () {
        return reader.read().then(function (step) {
          rest += step.done ? decoder.decode() : decoder.decode(step.value, { stream: true });
          for (var at = rest.indexOf('\n'); at >= 0; at = rest.indexOf('\n')) { line(rest.slice(0, at)); rest = rest.slice(at + 1); }
          if (!step.done) return next();
          if (rest) line(rest);
          // An answer that ended before its session line is a failure of the session itself.
          settleSession(project(receipt, { type: 'orch:error:internal', code: 'internal', title: '', detail: '', status: 502, request_id: '' }, true));
          return undefined;
        });
      };
      return next();
    }).catch(failSession).finally(function () { for (var settle of settles) settle(null); });
    return { session: answered, reads: reads };
  }
  var post = { method: 'POST', headers: { 'x-orch-csrf': '1' } };
  var pageHeaders = { 'x-orch-csrf': '1', 'x-orch-view': opened };
  try { pageHeaders['x-orch-timezone'] = scope.Intl.DateTimeFormat().resolvedOptions().timeZone; } catch { /* The optional timezone hint can be unavailable. */ }
  var initial = pageReads
    ? read('/api/v1/auth/session/open?' + pageReads.map(function (path) { return 'read=' + encodeURIComponent(path); }).join('&'), { method: 'POST', headers: pageHeaders })
    : read('/api/v1/auth/session', post);
  var answers = pageReads ? pageLines(initial, pageReads.length, pageReads[0]) : null;
  session = answers ? answers.session : initial;
  // A conversation that cannot be shown (nobody is signed in, or its opening was refused or did not come) holds nothing back.
  if (address && answers) {
    Promise.all([answers.session, answers.reads[pageReads.indexOf(openingRead)]]).then(function (both) {
      if (!both[0].response.ok || !both[1] || both[1].response.status !== 200) provider.contentShown();
    }, function () { provider.contentShown(); });
  }
  var grant = session.then(function (reply) {
    if (!reply.response.ok || stopped) return null;
    return reply.response.clone().json().then(function (data) {
      return data && data.user && typeof data.user.id === 'string' && typeof data.access_token === 'string' ? data : null;
    });
  });
  var authenticated = grant.then(function (data) {
    if (!data) return null;
    var headers = { Authorization: 'Bearer ' + data.access_token };
    try { headers['x-orch-timezone'] = scope.Intl.DateTimeFormat().resolvedOptions().timeZone; } catch { /* The optional timezone hint can be unavailable. */ }
    return headers;
  });
  function keep(path, own, answer, page) {
    controller.signal.addEventListener('abort', function () { own.abort(); }, { once: true });
    pendingReads.set(path, { controller: own, answer: answer, taken: false, page: page === true });
    answer.catch(function () { return undefined; });
  }
  if (answers) {
    pageReads.forEach(function (path, index) {
      var own = new scope.AbortController();
      keep('/api/v1' + path, own, Promise.all([grant, answers.reads[index]]).then(function (both) {
        if (!both[0] || !both[1] || stopped || own.signal.aborted) return null;
        both[1].authorization = 'Bearer ' + both[0].access_token;
        if (!address || path === openingRead) return both[1];
        // A conversation's other reads (the shell's, its panels') are taken once it is shown, as they were asked after it.
        return content.then(function () { return stopped || own.signal.aborted ? null : both[1]; });
      }), true);
    });
  }
  // The dispatched address already identifies the public feature code while its data is in flight.
  if (address) release(true);
  var shellController = new scope.AbortController();
  if (!answers) keep('/api/v1/me/bootstrap', shellController, authenticated.then(function (headers) {
    if (!headers || stopped) return null;
    return content.then(function () {
      if (stopped || shellController.signal.aborted) return null;
      return read('/api/v1/me/bootstrap', { method: 'GET', headers: headers, signal: shellController.signal }).then(function (reply) {
        reply.authorization = headers.Authorization; return reply;
      });
    });
  }));
  if (storageController) {
    keep(storagePath, storageController, grant.then(function (data) {
      if (!data || stopped || storageController.signal.aborted || data.user.is_system_admin !== true) return null;
      // Storage checks this session's current admin mode on the server.
      var authorization = 'Bearer ' + data.access_token;
      return read(storagePath, { method: 'GET', headers: { Authorization: authorization, 'x-orch-view': scope.location.pathname }, signal: storageController.signal }).then(function (reply) {
        reply.authorization = authorization; return reply;
      });
    }));
  }
  authenticated.then(function (headers) { release(!!headers && !stopped); }, function () { provider.contentShown(); release(false); });
  preload(plan.entry || []);
  function preloadKept(list, behind) {
    for (var kept of list) {
      if (/\.js$/.test(kept)) { preload([kept], behind); continue; }
      if (held.has('/' + kept)) continue;
      held.add('/' + kept);
      // Styles are applied by the code that needs them, and words are read with fetch: both are only fetched here, in the
      // same mode (anonymous) as the stylesheet or the fetch that takes them, or the browser fetches them a second time.
      var keptFile = scope.document.createElement('link');
      keptFile.rel = 'preload'; keptFile.href = '/' + kept; keptFile.crossOrigin = 'anonymous';
      keptFile.setAttribute('as', /\.json$/.test(kept) ? 'fetch' : 'style');
      if (behind) keptFile.fetchPriority = 'low';
      scope.document.head.appendChild(keptFile);
    }
  }
  preloadKept(keptFiles);
  // The sign-in document carries its own card (`build/login-card.ts`): this paints it, from the inert templates the build put in
  // the document, and from the installation's public policy the edge put in with it. It runs from a script right after the
  // templates, so that the card is on the page with the document and before any file arrives. It reads no password and sends
  // nothing: a Sign in pressed before the application is here is only recorded, and the application sends it when it takes
  // the card over (`shell/staticCard.ts`). Wherever the installation offers the name and password form the card is drawn, whatever
  // else its policy adds: what stands above the fields (the administrators' banner, the notice of a changed address) and the place
  // of the human check between the fields and the button are drawn empty or with their words here, so that nothing the person
  // may be typing into moves when the application takes over; what stands under the button (a provider's buttons, the link to a
  // code by mail) and what the check shows in its place are added by the application, below.
  var sheetsReady = Promise.resolve();
  function paintCard(script) {
    var doc = scope.document;
    // Each sheet stands where the full document has it, after the card's cut of it and before the sheets the document carries.
    var after = doc.querySelector('style[data-orch-card-style]');
    var sheets = ((script && script.getAttribute('data-sheets')) || '').split(' ').filter(Boolean).map(function (href) {
      return new Promise(function (resolve) {
        // Added by script, the stylesheet does not hold the first draw back; the application waits for it before it draws.
        var link = doc.createElement('link');
        link.rel = 'stylesheet'; link.crossOrigin = 'anonymous'; link.href = href;
        link.addEventListener('load', resolve); link.addEventListener('error', resolve);
        if (after) { after.after(link); after = link; } else doc.head.appendChild(link);
      });
    });
    sheetsReady = Promise.all(sheets);
    var meta = loginMeta, appearance = deviceAppearance();
    if (!isLogin.test(scope.location.pathname) || !meta || !formPolicy(meta, appearance.locale)) return;
    var template = doc.querySelector('template[data-orch-card="' + appearance.locale + '"]');
    var root = doc.getElementById('root');
    if (!template || !root) return;
    var root_ = doc.documentElement;
    root_.dataset.theme = appearance.theme === 'system' ? (scope.matchMedia && scope.matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light') : appearance.theme;
    root_.dataset.density = appearance.density; root_.lang = appearance.locale;
    var holder = doc.createElement('div');
    holder.setAttribute('data-orch-static-card', ''); holder.className = 'bg-bg-inset';
    holder.appendChild(template.content.cloneNode(true));
    var name = holder.querySelector('[data-orch-name]'), version = holder.querySelector('[data-orch-version]'), foot = holder.querySelector('[data-orch-foot]');
    if (name) name.textContent = meta.name;
    if (version) version.textContent = version.textContent.replace('@@version@@', meta.version);
    var mode = meta.registration_mode === 'closed' || meta.registration_mode === 'invite' ? meta.registration_mode : 'open';
    var line = doc.querySelector('template[data-orch-foot="' + appearance.locale + ':' + mode + '"]');
    if (foot && line) foot.replaceChildren(line.content.cloneNode(true));
    var groups = holder.querySelectorAll('[data-segmented]');
    for (var each of groups[0] ? groups[0].querySelectorAll('[data-segment-value]') : []) {
      if (meta.locales.indexOf(each.getAttribute('data-segment-value')) < 0) each.closest('[data-choice-layout]').remove();
    }
    var chosen = groups[1] ? groups[1].querySelector('[data-segment-value="' + appearance.theme + '"]') : null;
    if (chosen) { chosen.setAttribute('aria-checked', 'true'); chosen.setAttribute('data-state', 'checked'); }
    var form = holder.querySelector('form'), button = holder.querySelector('button[type="submit"]');
    // Where the system asks the human check of signing in, its place (a box for a widget, or nothing but the gap) is held empty.
    var human = meta.human_check;
    if (button && human && Array.isArray(human.acts) && human.acts.indexOf('sign_in') >= 0) {
      var place = doc.querySelector('template[data-orch-check="' + appearance.locale + ':' + (human.mode === 'checkbox' ? 'box' : 'unseen') + '"]');
      if (place) button.parentNode.insertBefore(place.content.cloneNode(true), button);
    }
    // Above the page: the notice of the administrators, and the one of a changed address, as the frame draws them.
    var page = holder.firstElementChild, bands = [];
    var notice = addressNotice(meta);
    if (notice) bands.push(band('address', doc.querySelector('template[data-orch-band="' + appearance.locale + ':address"]'), null, meta.public_url));
    if (meta.banner && bannerUp(meta.banner)) {
      bands.push(band(meta.banner.level === 'warning' ? 'warning' : 'info', doc.querySelector('template[data-orch-band="' + appearance.locale + ':' + (meta.banner.level === 'warning' ? 'warning' : 'info') + '"]'), meta.banner.text));
    }
    for (var each_ of bands.reverse()) if (each_ && page) page.insertBefore(each_, page.firstChild);
    if (form) form.addEventListener('submit', function (event) {
      // The form is a POST that is never sent from here: no password goes into an address, a request or a record.
      event.preventDefault();
      if (holder.hasAttribute('data-orch-submit')) return;
      holder.setAttribute('data-orch-submit', '');
      if (button) button.setAttribute('aria-busy', 'true');
    });
    if (template.getAttribute('data-title')) doc.title = template.getAttribute('data-title') + ' \u00b7 ' + (meta.name === '' ? 'Orch' : meta.name);
    root.parentNode.insertBefore(holder, root);
    var user = holder.querySelector('input[autocomplete="username"]');
    if (user) user.focus({ preventScroll: true });
  }
  // Whether the installation offers the name and password form, in a language the card is drawn in.
  function formPolicy(meta, locale) {
    return meta.local_login === true && meta.needs_setup === false && Array.isArray(meta.locales) && meta.locales.indexOf(locale) >= 0;
  }
  // The administrators' banner is up until it ends (`features/auth/Frame.tsx`).
  function bannerUp(banner) { return !(banner.until && Date.parse(banner.until) <= Date.now()); }
  // Whether the frame draws the notice of a changed public address here (`shell/PublicAddressNotice.tsx`): the address this page
  // was opened at is none of the installation's.
  function addressNotice(meta) {
    if (!meta.public_url || !(meta.public_address_revision > 1)) return false;
    try {
      var primary = new URL(meta.public_url), here = scope.location.origin;
      var same = primary.origin === here || (meta.alternate_urls || []).some(function (other) { try { return new URL(other).origin === here; } catch { return false; } });
      return /^https?:$/.test(primary.protocol) && !same;
    } catch { return false; }
  }
  // One band from its inert template: its text, and for the changed address its link.
  function band(kind, template, text, address) {
    if (!template) return null;
    var piece = template.content.cloneNode(true), words = piece.querySelector('p'), link = piece.querySelector('a');
    if (text && words) words.textContent = text;
    if (address && link) link.setAttribute('href', address);
    return piece;
  }
  // How this device looks, as `lib/deviceAppearance.ts` reads it.
  function deviceAppearance() {
    var found = { theme: 'system', density: 'comfortable', locale: deviceLocale() };
    try {
      var kept = JSON.parse(scope.localStorage.getItem('orch.appearance') || 'null');
      if (kept && (kept.theme === 'light' || kept.theme === 'dark' || kept.theme === 'system')) found.theme = kept.theme;
      if (kept && (kept.density === 'compact' || kept.density === 'comfortable')) found.density = kept.density;
    } catch { /* A device without its storage draws as its browser does. */ }
    return found;
  }
  if (isLogin.test(scope.location.pathname)) scope.__orchCard = paintCard;
  function deviceLocale() {
    try {
      var kept = JSON.parse(scope.localStorage.getItem('orch.appearance') || 'null');
      if (kept && (kept.locale === 'en' || kept.locale === 'zh-CN')) return kept.locale;
    } catch { /* A device without its storage draws in its browser's language. */ }
    for (var language of (scope.navigator && scope.navigator.languages) || []) {
      if (language === 'en' || language === 'zh-CN') return language;
      if (/^zh/i.test(language)) return 'zh-CN';
      if (/^en/i.test(language)) return 'en';
    }
    return 'en';
  }
  if (isLogin.test(scope.location.pathname)) {
    // The words of the sign-in page (the document names their parts) are asked for with the document, in the device's language,
    // not once the entry has run.
    var loginWords = scope.document.querySelector('meta[name="orch-login-words"]');
    if (loginWords) preloadKept(loginWords.content.split(' ').filter(Boolean).map(function (part) { return 'assets/words/' + deviceLocale() + '-' + part + '.json'; }));
    preload(files);
    if (plan.application) {
      preload([plan.application.file]);
      var styles = new Set();
      for (var style of scope.document.querySelectorAll('link[rel="stylesheet"], link[rel="preload"][as="style"]')) styles.add(style.getAttribute('href'));
      for (var carried of scope.document.querySelectorAll('style[data-orch-sheet]')) styles.add(carried.getAttribute('data-orch-sheet'));
      for (var file of plan.application.styles) {
        var href = '/' + file;
        if (styles.has(href)) continue;
        styles.add(href);
        var styleLink = scope.document.createElement('link');
        styleLink.rel = 'preload'; styleLink.setAttribute('as', 'style'); styleLink.href = href; styleLink.crossOrigin = 'anonymous';
        scope.document.head.appendChild(styleLink);
      }
    }
    release(false);
    // What signing in will need is asked behind the application's own file, from here: a person (or a password manager) who submits at
    // once has it already, and the application's file is asked first, at its own priority.
    scope.__orchSignInReady();
  }
  var navigation = scope.performance && scope.performance.getEntriesByType ? scope.performance.getEntriesByType('navigation')[0] : null;
  var multiplexed = !!navigation && /^(h2|h3)/.test(navigation.nextHopProtocol);
  // A document the worker answered names no protocol: its code is in the browser's cache, as the document was.
  var answeredHere = !!navigation && navigation.nextHopProtocol === '';
  // Over HTTP/1.1 the application's code and the frame's words are asked for at once, on connections of their own: they are
  // the largest files before a page's first content, and asking for them once the entry had run put the entry's whole
  // transfer before them on a first visit. A document from the network (a browser that has not opened the application in
  // this release) asks for the frame's and the screen's code and words at once too: asked for once the session had
  // answered and the shell had painted (or once the code had run, for the screen's words and its reads' code), they came in
  // waves after it. Over h2 the one connection is left to the session and the entry until the shell has painted, and the
  // rest comes with the page's code then. A returning page asks for them with the files it kept, from the browser's cache.
  // The browser answers requests of one kind in the order they were asked, six at a time: the code that starts the page goes first
  // (the entry above, the application, the frame, the screen), then the words that the first draw reads.
  if (!multiplexed && !isLogin.test(scope.location.pathname)) {
    if (plan.application) preload([plan.application.file]);
    if (!answeredHere) { preload(plan.common || []); preload(files); }
    preloadKept(frameWords);
    if (!answeredHere) preloadKept(pageWords);
    preloadMounted();
  }
  // Scripts run, and the code of a returning page is asked from the cache, once the shell has painted: at once where nothing
  // shares a connection with the session (over h2, and from the cache); over HTTP/1.1 also once the session has answered.
  if (multiplexed || answeredHere) release(false);
})
