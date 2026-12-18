//! A thread bound to a model pool whose policy chooses a member of another provider: the thread is switched to it
//! by the ordinary switch, and the turn begins on the other side; a person's own switch to a pool keeps the pool.
use super::*;
use crate::pool_support::{model_pool, model_rule};

async fn bind_directly(w: &Forks, thread: Id, pool: Id) {
    sqlx::query("INSERT INTO thread_model_pools (thread_id, pool_id) VALUES ($1, $2)")
        .bind(thread)
        .bind(pool)
        .execute(w.s.rig.db.pool())
        .await
        .unwrap();
}

#[tokio::test]
async fn a_turn_whose_member_runs_on_another_provider_switches_the_thread_and_begins_there() {
    let w = Forks::new().await;
    let s = &w.s;
    let thread = w.thread_with_history("Across providers").await;
    // The policy chooses the member of the second provider first.
    let pool = model_pool(
        s,
        "Across providers",
        "ordered",
        &[
            model_rule(w.provider, MODEL),
            model_rule(s.on.provider, MODEL),
        ],
        Some(&s.ada),
    )
    .await;
    bind_directly(&w, thread, pool).await;
    let sent = s
        .say(
            &s.ada,
            thread,
            "Go on, elsewhere",
            Delivery::Queue,
            "elsewhere-1",
        )
        .await;
    assert!(sent.status.is_success(), "{:?}", sent.body);
    eventually(
        "the thread is switched to the member's provider",
        || async {
            w.count("SELECT count(*) FROM jobs WHERE kind = 'thread_fork'")
                .await
                == 1
        },
    )
    .await;
    let job: Id = sqlx::query_scalar("SELECT id FROM jobs WHERE kind = 'thread_fork'")
        .fetch_one(s.rig.db.pool())
        .await
        .unwrap();
    let done = w.ended(&s.ada, job).await;
    assert_eq!(done.state, JobState::Succeeded, "{:?}", done.error);
    let start = s.rig.turn_start(thread, 1).await;
    assert!(start.text.contains("Go on, elsewhere"));
    let after = w.read(&s.ada, thread).await;
    assert_eq!(
        after.binding.as_ref().map(|binding| binding.provider.id),
        Some(w.provider),
        "the thread stands on the provider of the member"
    );
    let served: (String, Id) =
        sqlx::query_as("SELECT pool_name, provider_id FROM turn_model_pools WHERE turn_id = $1")
            .bind(start.turn_id)
            .fetch_one(s.rig.db.pool())
            .await
            .unwrap();
    assert_eq!(served, ("Across providers".to_owned(), w.provider));
    let kept: Option<Id> =
        sqlx::query_scalar("SELECT pool_id FROM thread_model_pools WHERE thread_id = $1")
            .bind(thread)
            .fetch_optional(s.rig.db.pool())
            .await
            .unwrap();
    assert_eq!(
        kept,
        Some(pool),
        "the switch keeps the pool the thread is bound to"
    );
    assert_eq!(
        w.count("SELECT count(*) FROM jobs WHERE kind = 'thread_fork'")
            .await,
        1,
        "one switch served the input"
    );
}

#[tokio::test]
async fn a_persons_switch_to_a_pool_binds_the_pool_and_a_switch_to_a_model_lets_go_of_it() {
    let w = Forks::new().await;
    let s = &w.s;
    let thread = w.thread_with_history("A pool by hand").await;
    let pool = model_pool(
        s,
        "By hand",
        "ordered",
        &[model_rule(w.provider, MODEL)],
        Some(&s.ada),
    )
    .await;
    let to_pool = ForkRequest {
        to: Some(ForkTo {
            provider_id: Some(w.provider),
            agent_id: Some(w.agent),
            model: Some(MODEL.to_owned()),
            pool_id: Some(pool),
            ..ForkTo::default()
        }),
        ..w.to_second()
    };
    let plan = w.plan(&s.ada, thread, &to_pool).await.ok();
    assert!(plan.blockers.is_empty(), "{:?}", plan.blockers);
    let job = w.carry_out(&s.ada, thread, &plan).await.ok();
    assert_eq!(w.ended(&s.ada, job.id).await.state, JobState::Succeeded);
    let bound: Option<Id> =
        sqlx::query_scalar("SELECT pool_id FROM thread_model_pools WHERE thread_id = $1")
            .bind(thread)
            .fetch_optional(s.rig.db.pool())
            .await
            .unwrap();
    assert_eq!(bound, Some(pool));
    // A member the pool does not have is not asked for.
    let elsewhere = ForkRequest {
        to: Some(ForkTo {
            provider_id: Some(s.on.provider),
            agent_id: Some(s.on.agent),
            model: Some(MODEL.to_owned()),
            pool_id: Some(pool),
            ..ForkTo::default()
        }),
        ..w.to_second()
    };
    let refused = w.plan(&s.ada, thread, &elsewhere).await.ok();
    assert!(
        !refused.blockers.is_empty(),
        "the pool does not offer the first provider"
    );
    // A switch back to a model names no pool: the thread is bound to the model again.
    let to_model = ForkRequest {
        to: Some(ForkTo {
            provider_id: Some(s.on.provider),
            agent_id: Some(s.on.agent),
            model: Some(MODEL.to_owned()),
            ..ForkTo::default()
        }),
        ..w.to_second()
    };
    let plan = w.plan(&s.ada, thread, &to_model).await.ok();
    assert!(plan.blockers.is_empty(), "{:?}", plan.blockers);
    let job = w.carry_out(&s.ada, thread, &plan).await.ok();
    assert_eq!(w.ended(&s.ada, job.id).await.state, JobState::Succeeded);
    let bound: Option<Id> =
        sqlx::query_scalar("SELECT pool_id FROM thread_model_pools WHERE thread_id = $1")
            .bind(thread)
            .fetch_optional(s.rig.db.pool())
            .await
            .unwrap();
    assert_eq!(bound, None);
}
