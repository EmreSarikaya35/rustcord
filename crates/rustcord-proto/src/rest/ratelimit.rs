use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use reqwest::header::HeaderMap;

/// Most requests started within [`PACE_WINDOW`], whatever their routes. A
/// person clicking around stays far below this; it only spreads out bursts,
/// such as many things asked for at the same moment.
const PACE_LIMIT: usize = 8;
const PACE_WINDOW: Duration = Duration::from_secs(1);

/// Discord's edge blocks an address that gets too many refused answers
/// (401, 403, 429) in ten minutes. The client stops by itself long before
/// that, so that a mistake somewhere cannot turn into a stream of them.
const REFUSED_LIMIT: usize = 100;
const REFUSED_WINDOW: Duration = Duration::from_secs(600);

/// Why a request may not be sent at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Blocked {
    /// The limit lasts longer than the caller is willing to wait.
    For(Duration),
    /// The token was refused before; asking again cannot work.
    Unauthorized,
}

/// Tracks when each route, and the API as a whole, may be called again.
#[derive(Debug, Default)]
pub(crate) struct Limiter {
    state: Mutex<State>,
}

#[derive(Debug, Default)]
struct State {
    global_until: Option<Instant>,
    route_until: HashMap<String, Instant>,
    /// When the latest requests were started.
    started: VecDeque<Instant>,
    /// When the latest refused answers arrived.
    refused: VecDeque<Instant>,
    unauthorized: bool,
}

impl Limiter {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Waits until `route` may be called, and counts the call. If that is
    /// further away than `max_wait`, returns the remaining time as an error
    /// instead of waiting.
    pub(crate) async fn wait(&self, route: &str, max_wait: Duration) -> Result<(), Blocked> {
        // Checked again after sleeping: a global limit may have been set by
        // another request in the meantime.
        loop {
            let deadline = match self.next_slot(route)? {
                Some(deadline) => deadline,
                None => return Ok(()),
            };
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining > max_wait {
                return Err(Blocked::For(remaining));
            }
            tokio::time::sleep_until(deadline.into()).await;
        }
    }

    /// `None` when the request may start now, which is then counted;
    /// otherwise the moment to look again.
    fn next_slot(&self, route: &str) -> Result<Option<Instant>, Blocked> {
        let now = Instant::now();
        let mut state = self.state();
        if state.unauthorized {
            return Err(Blocked::Unauthorized);
        }
        if state
            .route_until
            .get(route)
            .is_some_and(|until| *until <= now)
        {
            state.route_until.remove(route);
        }
        let limited = state
            .global_until
            .max(state.route_until.get(route).copied())
            .filter(|until| *until > now);
        if limited.is_some() {
            return Ok(limited);
        }
        while state
            .refused
            .front()
            .is_some_and(|at| now.duration_since(*at) >= REFUSED_WINDOW)
        {
            state.refused.pop_front();
        }
        if state.refused.len() >= REFUSED_LIMIT {
            return Ok(state.refused.front().map(|at| *at + REFUSED_WINDOW));
        }
        while state
            .started
            .front()
            .is_some_and(|at| now.duration_since(*at) >= PACE_WINDOW)
        {
            state.started.pop_front();
        }
        if state.started.len() >= PACE_LIMIT {
            return Ok(state.started.front().map(|at| *at + PACE_WINDOW));
        }
        state.started.push_back(now);
        Ok(None)
    }

    /// Records the rate limit headers of a response.
    pub(crate) fn observe(&self, route: &str, headers: &HeaderMap) {
        if number(headers, "x-ratelimit-remaining") == Some(0.0)
            && let Some(reset_after) = number(headers, "x-ratelimit-reset-after")
        {
            self.block(route, false, seconds(reset_after));
        }
    }

    pub(crate) fn block(&self, route: &str, global: bool, duration: Duration) {
        let until = Instant::now() + duration;
        let mut state = self.state();
        if global {
            state.global_until = state.global_until.max(Some(until));
        } else {
            state.route_until.insert(route.to_owned(), until);
        }
    }

    /// Counts an answer that refused the request: 401, 403 or 429.
    pub(crate) fn refused(&self) {
        self.state().refused.push_back(Instant::now());
    }

    /// The token itself was refused: nothing is sent with it any more.
    pub(crate) fn unauthorized(&self) {
        self.state().unauthorized = true;
    }
}

/// The number in a header, if it is there and is one.
pub(crate) fn number(headers: &HeaderMap, name: &str) -> Option<f64> {
    headers.get(name)?.to_str().ok()?.trim().parse::<f64>().ok()
}

/// Converts a number of seconds from the API into a duration, treating
/// anything nonsensical as zero.
pub(crate) fn seconds(value: f64) -> Duration {
    Duration::try_from_secs_f64(value).unwrap_or_default()
}
