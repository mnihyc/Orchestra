//! The commands a program lists when its session opens are kept with the segment; the last report replaces the one
//! before, and a report makes no item, input or turn.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test fails by panicking"
)]

mod common;

use common::{World, eventually, queued};
use orch_agent_contract::events::{ProgramCommand, ProgramCommandKind, ProgramCommands};
use orch_authz::Caller;
use orch_types::Json;

fn listed(names: &[&str]) -> ProgramCommands {
    ProgramCommands {
        program: "Claude Code".into(),
        commands: names
            .iter()
            .map(|name| ProgramCommand {
                name: format!("/{name}"),
                description: None,
                kind: (*name == "review").then_some(ProgramCommandKind::Skill),
            })
            .collect(),
        total: u32::try_from(names.len()).unwrap(),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_last_list_a_program_reported_is_kept_and_adds_no_item() {
    let world = World::new().await;
    let thread = world.thread("Commands").await;
    world
        .engine()
        .submit_input(&Caller::session(world.ada), thread, queued("Go"))
        .await
        .unwrap();
    world.run_turn(thread, 0, "Done").await;
    let items = world
        .count("SELECT count(*) FROM items WHERE thread_id=$1", thread)
        .await;
    for names in [
        &["compact", "review"][..],
        &["compact", "review", "init"][..],
    ] {
        world
            .say(
                thread,
                orch_link_contract::events::Event::ProgramCommands(listed(names)),
            )
            .await;
    }
    eventually("the last list is kept", || async {
        let kept: Option<Json> = world
            .scalar(
                "SELECT program_commands FROM segments WHERE thread_id=$1",
                thread,
            )
            .await;
        kept.is_some_and(|kept| kept["total"] == 3)
    })
    .await;
    let kept: Json = world
        .scalar(
            "SELECT program_commands FROM segments WHERE thread_id=$1",
            thread,
        )
        .await;
    assert_eq!(kept["program"], "Claude Code");
    assert_eq!(kept["commands"][1]["name"], "/review");
    assert_eq!(kept["commands"][1]["kind"], "skill");
    assert_eq!(
        world
            .count("SELECT count(*) FROM items WHERE thread_id=$1", thread)
            .await,
        items
    );
}
