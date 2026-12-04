//! Answers a request asks of the database more than once and that nothing in one attempt of its transaction can change.
//!
//! A request opts in with [`attempts_remembered`] (the authority facts a writer's attempt reads: governed ancestors,
//! pages, the caller's account; kept by `orch_db` and `orch_authz`, see `orch_authz::read_facts`) and/or
//! [`policies_remembered`] (the sharing policy of a node, read once). Both live for ONE attempt of the request's
//! transaction: [`forget`] is called where each attempt begins (`transaction_guard::begin`, which every attempt of these
//! routes goes through, including the second one of thread creation after the program was learned), so a second attempt
//! reads again what the first saw. They are seen by nothing but that request's future.
//!
//! The routes that opt in, and why none can change what it remembers within one attempt:
//! - `PUT`/`DELETE /nodes/{id}/settings/{key}` (attempt facts and policy): writes one setting row of the node and its
//!   model options; the policy is not remembered when the key is one of the two sharing keys.
//! - `POST /topics/{id}/threads` (attempt facts): makes a node, its page and its gifts; every such write ends reuse.
//! - `POST /threads/{id}/inputs` (attempt facts): queues an input; it writes no authority.

use orch_authz::Policy;
use orch_types::Id;
use std::cell::RefCell;
use std::collections::HashMap;
use std::future::Future;

tokio::task_local! {
    static POLICIES: RefCell<HashMap<Id, Policy>>;
}

pub use orch_authz::read_facts::attempts_remembered;

/// Runs `work` with the sharing policy of each node read once. Only for a request that does not write
/// `sharing.allow_external` or `sharing.allow_holders` and does not move or make nodes.
pub async fn policies_remembered<F: Future>(work: F) -> F::Output {
    POLICIES.scope(RefCell::new(HashMap::new()), work).await
}

/// Starts a new attempt: forgets every policy this request has remembered.
pub fn forget() {
    let _ = POLICIES.try_with(|known| known.borrow_mut().clear());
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_policy_learned_in_one_attempt_is_not_known_in_the_next() {
        let node = orch_types::new_id();
        assert!(policy_known(node).is_none());
        policies_remembered(async {
            policy_learned(
                node,
                Policy {
                    owners_name_outsiders: false,
                    holders_share: true,
                },
            );
            assert!(policy_known(node).is_some());
            forget();
            assert!(
                policy_known(node).is_none(),
                "the next attempt reads it again"
            );
        })
        .await;
    }
}
