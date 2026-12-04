//! Answers a request asks of the database more than once and that nothing in one attempt of its transaction can change.
//!
//! A request opts in with [`policies_remembered`] (the sharing policy of a node, read once) and/or [`chains_remembered`]
//! (the chain of a node from its root org, read once). A memo lives for ONE attempt of the request's transaction:
//! [`forget`] is called where each attempt begins (`transaction_guard::begin`, which every attempt of these routes goes
//! through, including the second one of thread creation after the program was learned), so a second attempt reads again what
//! the first saw and never resolves along a chain or a policy another transaction has since changed. The memos are seen by
//! nothing but that request's future.
//!
//! The routes that opt in, and why none can change what it remembers within one attempt:
//! - `PUT`/`DELETE /nodes/{id}/settings/{key}` (chain and policy): writes one setting row of the node and its model options;
//!   it moves no node, and the policy is not remembered when the key is one of the two sharing keys.
//! - `POST /topics/{id}/threads` (chain): makes a node under the topic; the chain of the topic and of every node read before
//!   is the same after, and a node made here is read only after it exists (it is not in the memo before).
//! - `POST /threads/{id}/inputs` (chain): queues an input; it moves, deletes and makes no node.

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

/// Starts a new attempt: forgets every policy and chain this request has remembered.
pub fn forget() {
    let _ = POLICIES.try_with(|known| known.borrow_mut().clear());
    orch_settings::resolver::forget_chains();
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
