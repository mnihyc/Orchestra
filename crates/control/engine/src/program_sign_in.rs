//! A program's sign-in lost and found again is followed at once, both ways.
//!
//! A machine reports what each of its programs says of its own sign-in. When the report changes it (the stored
//! report keeps the change until it is acted on, see `set_machine_facts`), the subscription providers kept on that
//! machine for that program are read now, not at the next sweep: a program that lost its sign-in leaves a provider
//! that was ready in `needs_setup` within seconds, before anyone sends a message; a program that is signed in again
//! releases the providers a refusal held (the refusal was of the credential that was there before the login
//! changed, as a new completed sign-in through Orch is proof for the same) and wakes the threads that waited.

use crate::{Engine, EngineError};
use orch_db::queries::resources as rows;
use orch_types::Id;

/// How many machines with a change nobody has acted on one pass of the schedule takes up.
const MACHINES_PER_PASS: i64 = 50;

impl Engine {
    /// Acts on what the reports of `machine` changed in its programs' sign-ins.
    pub async fn follow_program_sign_ins(&self, machine: Id) -> Result<(), EngineError> {
        let changes = {
            let mut conn = self.inner.db.acquire().await?;
            rows::take_program_sign_in_changes(&mut conn, machine).await?
        };
        for (kind, state) in changes {
            let providers: Vec<(Id, String)> = {
                let mut conn = self.inner.db.acquire().await?;
                sqlx::query_as(
                    "SELECT id, status FROM providers
                      WHERE COALESCE(key_machine_id, machine_id) = $1 AND harness_kind = $2
                        AND kind = 'subscription' AND deleted_at IS NULL ORDER BY id",
                )
                .bind(machine)
                .bind(&kind)
                .fetch_all(&mut *conn)
                .await
                .map_err(orch_db::DbError::from)?
            };
            for (provider, status) in providers {
                let wanted = match state.as_str() {
                    "signed_in" => matches!(status.as_str(), "needs_setup" | "error"),
                    "not_signed_in" => matches!(status.as_str(), "ready" | "exhausted"),
                    _ => false,
                };
                if !wanted {
                    continue;
                }
                if state == "signed_in" && status == "error" {
                    self.release_refused_provider(provider).await?;
                }
                let engine = self.clone();
                tokio::spawn(async move {
                    if let Err(error) = engine.refresh_provider_now(provider).await {
                        tracing::debug!(%provider, %error, "the provider could not be read after its program's sign-in changed");
                    }
                });
            }
        }
        Ok(())
    }

    /// The schedule's look at the changes that the machine's own report did not get to act on (a restart, a
    /// database that was away at that moment).
    pub(crate) async fn follow_waiting_program_sign_ins(&self) -> Result<(), EngineError> {
        let machines = {
            let mut conn = self.inner.db.acquire().await?;
            rows::machines_with_program_sign_in_changes(&mut conn, MACHINES_PER_PASS).await?
        };
        for machine in machines {
            self.follow_program_sign_ins(machine).await?;
        }
        Ok(())
    }

    async fn release_refused_provider(&self, provider: Id) -> Result<(), EngineError> {
        let mut tx = self.inner.db.begin().await?;
        let finished = {
            let mut unit = crate::unit::Unit::new(&mut tx, self.inner.clock.now());
            self.accept_provider(&mut unit, provider).await?;
            unit.finish().await?
        };
        self.commit(tx, finished).await?;
        Ok(())
    }
}
