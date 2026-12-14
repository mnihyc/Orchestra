//! Periodic process maintenance runs independently of browser requests.
use orch_telemetry::metrics::Readings;

pub(super) async fn run(readings: &Readings) {
    readings.upkeep();
    orch_heap::give_back().await;
}
