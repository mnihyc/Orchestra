//! The one store of what a request's writer attempt reads more than once: see `orch_authz::read_facts` (the caller's
//! account, the pages) and `orch_db` (governed ancestors, roles, participation, stored settings). A request opts in with
//! [`attempts_remembered`]; each attempt of its transaction (`transaction_guard::begin`) starts empty, and a write of what
//! a fact is read from ends its reuse.
//!
//! A route may opt in only if every rollback to a savepoint that it can reach discards what the attempt remembered
//! (`orch_db::pool::rollback_query`, or `discard_attempt()` before a nested rollback).
//!
//! The routes that opt in:
//! - `PUT`/`DELETE /nodes/{id}/settings/{key}`: its own setting write ends the reuse of stored settings.
//! - `POST /topics/{id}/threads`: the node, its page and its gifts end the reuse of authority facts as they are written.
//! - `POST /skills`: a skill is made in guarded transactions of its own; its creation writes the new skill's page, which ends
//!   the reuse of authority facts as it is written, and it reaches no rollback to a savepoint.
//! - `POST /threads/{id}/inputs`: queues an input; it writes no authority, and drops the sender's draft with it.
//! - `PATCH /environments/{id}`: its name, values and home; a move of the home judges its pages in a trial that ends through
//!   `access::end_trial`, which forgets what the attempt remembered, and the route reaches no other rollback to a savepoint.

pub use orch_authz::read_facts::attempts_remembered;
