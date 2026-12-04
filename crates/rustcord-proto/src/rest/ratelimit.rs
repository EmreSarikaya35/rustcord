use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use reqwest::header::HeaderMap;

/// Tracks when each route, and the API as a whole, may be called again.
#[derive(Debug, Default)]
pub(crate) struct Limiter {
    state: Mutex<State>,
}

#[derive(Debug, Default)]
struct State {
    global_until: Option<Instant>,
    route_until: HashMap<String, Instant>,
}

impl Limiter {
    /// Waits until `route` may be called. If that is further away than
    /// `max_wait`, returns the remaining time as an error instead of waiting.
    pub(crate) async fn wait(&self, route: &str, max_wait: Duration) -> Result<(), Duration> {
        // Checked again after sleeping: a global limit may have been set by
        // another request in the meantime.
        while let Some(deadline) = self.blocked_until(route) {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining > max_wait {
                return Err(remaining);
            }
            tokio::time::sleep_until(deadline.into()).await;
        }
        Ok(())
    }

    fn blocked_until(&self, route: &str) -> Option<Instant> {
        let now = Instant::now();
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state
            .route_until
            .get(route)
            .is_some_and(|until| *until <= now)
        {
            state.route_until.remove(route);
        }
        let deadline = state
            .global_until
            .max(state.route_until.get(route).copied());
        deadline.filter(|until| *until > now)
    }

    /// Records the rate limit headers of a response.
    pub(crate) fn observe(&self, route: &str, headers: &HeaderMap) {
        let header = |name: &str| headers.get(name)?.to_str().ok()?.parse::<f64>().ok();
        if header("x-ratelimit-remaining") == Some(0.0)
            && let Some(reset_after) = header("x-ratelimit-reset-after")
        {
            self.block(route, false, seconds(reset_after));
        }
    }

    pub(crate) fn block(&self, route: &str, global: bool, duration: Duration) {
        let until = Instant::now() + duration;
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if global {
            state.global_until = state.global_until.max(Some(until));
        } else {
            state.route_until.insert(route.to_owned(), until);
        }
    }
}

/// Converts a number of seconds from the API into a duration, treating
/// anything nonsensical as zero.
pub(crate) fn seconds(value: f64) -> Duration {
    Duration::try_from_secs_f64(value).unwrap_or_default()
}
