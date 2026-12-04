//! Answers a request asks of the database more than once and that nothing in the request can change.
//!
//! A request that opts in with [`policies_remembered`] reads the sharing policy of a node once, and one that opts in with
//! [`chains_remembered`] reads the chain of a node from its root org once; the memos live as long as that request's future
//! and are seen by nothing else, so they can never serve another request's stale answer.

use orch_authz::Policy;
use orch_types::Id;
use std::cell::RefCell;
use std::collections::HashMap;
use std::future::Future;

tokio::task_local! {
    static POLICIES: RefCell<HashMap<Id, Policy>>;
}

pub use orch_settings::resolver::chains_remembered;

/// Runs `work` with the sharing policy of each node read once. Only for a request that does not write
/// `sharing.allow_external` or `sharing.allow_holders` and does not move or make nodes.
pub async fn policies_remembered<F: Future>(work: F) -> F::Output {
    POLICIES.scope(RefCell::new(HashMap::new()), work).await
}

/// The policy of `node` as this request already read it, when it opted in.
#[must_use]
pub fn policy_known(node: Id) -> Option<Policy> {
    POLICIES
        .try_with(|known| known.borrow().get(&node).copied())
        .ok()
        .flatten()
}

/// Notes the policy of `node` as read, for the rest of the request.
pub fn policy_learned(node: Id, policy: Policy) {
    let _ = POLICIES.try_with(|known| known.borrow_mut().insert(node, policy));
}
