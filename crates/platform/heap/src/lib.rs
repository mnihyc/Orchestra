//! Memory a program has freed goes back to the operating system, on one period for every program.
#![deny(unsafe_code)]
use std::time::Duration;

/// How often a program gives freed memory back. The period the API has always used for its own
/// upkeep: a trim walks the arenas once and returns at once when little is free.
pub const DEFAULT_PERIOD: Duration = Duration::from_secs(5);

/// Asks the C library to return every whole free page in its arenas. A no-op where there is no such
/// call. Blocks for as long as the walk takes: call it from a blocking thread.
pub fn give_back_free_memory() {
    release_free_pages();
}

/// Gives freed memory back every `period` until the returned guard is dropped.
/// Must be called inside a tokio runtime.
pub fn keep_giving_back(period: Duration) -> Upkeep {
    Upkeep(tokio::spawn(async move {
        let mut every = tokio::time::interval(period);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            every.tick().await;
            give_back().await;
        }
    }))
}

/// One trim on a blocking thread.
pub async fn give_back() {
    if let Err(error) = tokio::task::spawn_blocking(give_back_free_memory).await {
        tracing::debug!(%error, "heap upkeep ended early");
    }
}

/// Stops the timer when dropped.
pub struct Upkeep(tokio::task::JoinHandle<()>);
impl Drop for Upkeep {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[allow(
    unsafe_code,
    reason = "glibc exposes page reclamation through its C interface"
)]
fn release_free_pages() {
    // SAFETY: malloc_trim is thread-safe and takes a byte count, with no pointer or lifetime
    // preconditions. Zero asks glibc to return every available whole page in its free chunks.
    unsafe { libc::malloc_trim(0) };
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn release_free_pages() {}

#[cfg(all(test, target_os = "linux", target_env = "gnu"))]
mod tests {
    use std::io::{self, ErrorKind};

    fn resident_kib() -> io::Result<u64> {
        let rollup = std::fs::read_to_string("/proc/self/smaps_rollup")?;
        let value = rollup
            .lines()
            .find_map(|line| line.strip_prefix("Rss:"))
            .and_then(|field| field.split_whitespace().next())
            .ok_or_else(|| io::Error::new(ErrorKind::InvalidData, "missing Rss in smaps_rollup"))?;
        value
            .parse()
            .map_err(|error| io::Error::new(ErrorKind::InvalidData, error))
    }

    #[tokio::test]
    async fn freed_request_pages_go_back_while_live_neighbours_stay_intact() -> io::Result<()> {
        // Interleave small surviving buffers with a total of 64 MiB of request data.
        // The small allocations keep the surrounding arenas live after the requests finish.
        let mut requests = Vec::with_capacity(1024);
        let mut clients = Vec::with_capacity(1024);
        for _ in 0..1024 {
            requests.push(vec![0xa5_u8; 64 * 1024]);
            clients.push(vec![0x5a_u8; 2048]);
        }
        std::hint::black_box(&requests);
        let active = resident_kib()?;
        drop(requests);
        super::give_back().await;
        let idle = resident_kib()?;
        eprintln!("request buffers active {active} KiB, idle {idle} KiB");
        // Interior whole pages account for well over three quarters of each freed buffer.
        assert!(
            idle + 48 * 1024 <= active,
            "free request pages stayed resident"
        );
        assert!(
            clients
                .iter()
                .all(|client| client.iter().all(|&byte| byte == 0x5a))
        );
        Ok(())
    }
}
