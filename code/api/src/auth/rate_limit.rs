//! Rate limiting in process memory: a sliding window per key.
//!
//! Two budgets, both from docs/API.md §Rate limits:
//!
//! | scope | key | budget |
//! |---|---|---|
//! | login | IP + email | 5 attempts / 15 min |
//! | API with API key | key prefix | 600 requests / min |
//!
//! Why in memory instead of a collection: a login attempt must be counted
//! *before* Argon2 runs (that is the whole point of the limit), and a round trip
//! to Mongo per attempt would add latency to the endpoint an attacker is already
//! hammering. The trade-off is per-process scope: with N replicas the effective
//! budget is N times the configured one. That is documented as a speed bump, not
//! an authorization control; the account lock and the Argon2 cost are the real
//! defenses. The day a second replica exists, this module is the only thing that
//! has to change (behind the same API).
//!
//! Sliding window, not fixed bucket: a fixed window lets a caller spend 5
//! attempts at 14:59 and 5 more at 15:00, twice the intended rate at a boundary.
//! Each key keeps the instants of its attempts; an attempt is allowed only if
//! fewer than `limit` instants fall inside `[now - window, now]`.
//!
//! Cleanup is lazy: the queue of a key drops its expired instants on every check
//! (that is what makes the window slide), and every [`SWEEP_EVERY`] decisions the
//! whole map is swept so keys that stop being used do not accumulate for the life
//! of the process. No background task, no timer, nothing to shut down.

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Login: attempts allowed inside [`LOGIN_WINDOW`] for one IP+email pair.
pub const LOGIN_MAX_ATTEMPTS: u32 = 5;

/// Login: sliding window (ARQUITECTURA §6, API.md §Rate limits).
pub const LOGIN_WINDOW: Duration = Duration::from_secs(15 * 60);

/// Registration: attempts allowed inside [`REGISTER_WINDOW`] for one IP+email pair.
///
/// Registration gets its own, tighter budget because unlike login it creates
/// durable state and can be abused with unique email addresses.
pub const REGISTER_MAX_ATTEMPTS: u32 = 3;

/// Registration: sliding window.
pub const REGISTER_WINDOW: Duration = Duration::from_secs(15 * 60);

/// API keys: requests allowed inside [`API_WINDOW`] for one key.
pub const API_MAX_REQUESTS: u32 = 600;

/// API keys: sliding window.
pub const API_WINDOW: Duration = Duration::from_secs(60);

/// Decisions between two full sweeps of the key map.
///
/// Cheap enough to be invisible and frequent enough that an abandoned key lives
/// at most `SWEEP_EVERY` decisions past its window.
const SWEEP_EVERY: u64 = 128;

/// Rejection of a rate-limited attempt, with the wait it implies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateLimited {
    /// Time until the oldest attempt of the window expires.
    retry_after: Duration,
}

impl RateLimited {
    /// How long the caller should wait before retrying.
    pub fn retry_after(&self) -> Duration {
        self.retry_after
    }

    /// Value for the `Retry-After` header: whole seconds, never `0`.
    ///
    /// RFC 9110 wants seconds (or an HTTP date); returning `0` would invite an
    /// immediate retry that is still inside the window.
    pub fn retry_after_secs(&self) -> u64 {
        retry_after_secs(self.retry_after)
    }
}

/// Whole seconds to advertise in `Retry-After`, rounded up and clamped to `1`.
pub fn retry_after_secs(wait: Duration) -> u64 {
    let millis = wait.as_millis().div_ceil(1_000);
    u64::try_from(millis).unwrap_or(u64::MAX).max(1)
}

/// Sliding-window limiter for one budget.
pub struct RateLimiter {
    limit: u32,
    window: Duration,
    state: Mutex<State>,
}

/// Mutable half, behind one mutex: a single lock per decision, no per-key locks.
struct State {
    /// Attempt instants per key, oldest first.
    hits: HashMap<String, VecDeque<Instant>>,
    /// Monotonic counter used to schedule the lazy sweep.
    decisions: u64,
}

impl fmt::Debug for RateLimiter {
    /// Prints the budget, never the keys: a key carries the email of the user
    /// that tried to log in.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let tracked = self.state.lock().map_or(0, |state| state.hits.len());

        f.debug_struct("RateLimiter")
            .field("limit", &self.limit)
            .field("window", &self.window)
            .field("tracked_keys", &tracked)
            .finish()
    }
}

impl RateLimiter {
    /// A limiter that allows `limit` events per `window` and per key.
    pub fn new(limit: u32, window: Duration) -> Self {
        Self {
            limit,
            window,
            state: Mutex::new(State {
                hits: HashMap::new(),
                decisions: 0,
            }),
        }
    }

    /// Budget this limiter enforces.
    pub fn limit(&self) -> u32 {
        self.limit
    }

    /// Sliding window this limiter evaluates.
    pub fn window(&self) -> Duration {
        self.window
    }

    /// Registers one attempt for `key`, or reports the wait if the budget is spent.
    pub fn check(&self, key: &str) -> Result<(), RateLimited> {
        self.check_at(key, Instant::now())
    }

    /// [`RateLimiter::check`] with an injected clock.
    ///
    /// Public because the sliding-window behaviour must be testable without
    /// sleeping for fifteen minutes: production always goes through `check`.
    pub fn check_at(&self, key: &str, now: Instant) -> Result<(), RateLimited> {
        let mut state = self.lock();

        state.decisions = state.decisions.wrapping_add(1);
        let sweep = state.decisions.is_multiple_of(SWEEP_EVERY);

        if sweep {
            let window = self.window;
            state.hits.retain(|_, queue| {
                queue
                    .back()
                    .is_some_and(|last| now.saturating_duration_since(*last) < window)
            });
        }

        let window = self.window;
        let limit = usize::try_from(self.limit).unwrap_or(usize::MAX);
        let queue = state.hits.entry(key.to_owned()).or_default();

        while queue
            .front()
            .is_some_and(|first| now.saturating_duration_since(*first) >= window)
        {
            queue.pop_front();
        }

        if queue.len() >= limit {
            let oldest = queue.front().copied().unwrap_or(now);
            let elapsed = now.saturating_duration_since(oldest);
            return Err(RateLimited {
                retry_after: window.saturating_sub(elapsed),
            });
        }

        queue.push_back(now);
        Ok(())
    }

    /// Forgets every attempt of `key`.
    ///
    /// The login handler calls this after a successful authentication: a user
    /// who mistyped the password four times and then got in must not start the
    /// next session with one attempt left.
    pub fn reset(&self, key: &str) {
        let mut state = self.lock();
        state.hits.remove(key);
    }

    /// Forgets every key. Used by tests and by nothing else.
    pub fn reset_all(&self) {
        let mut state = self.lock();
        state.hits.clear();
        state.decisions = 0;
    }

    /// Keys currently tracked, after the lazy sweep. Tests only.
    pub fn tracked_keys(&self) -> usize {
        self.lock().hits.len()
    }

    /// A poisoned mutex only means another thread panicked holding it; the map
    /// is still consistent enough to keep enforcing limits, so recover instead
    /// of taking the whole process down.
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// Key for the login budget: IP plus normalized email.
///
/// The email is lowercased and trimmed because `Admin@Example.com` and
/// `admin@example.com` are the same account: keying them apart would multiply
/// the budget by the number of spellings of the same address.
pub fn login_key(ip: &str, email: &str) -> String {
    format!("login:{}:{}", ip.trim(), email.trim().to_ascii_lowercase())
}

/// Key for the API budget: the key prefix, never the secret.
pub fn api_key_key(prefix: &str) -> String {
    format!("api:{}", prefix.trim())
}

/// Process-wide login limiter (5 attempts / 15 min).
///
/// One instance for the whole process, so every route and every future handler
/// (F2-04) shares the same budget; `OnceLock` because `Config` cannot hold a
/// mutex and the limiter has no configuration.
pub fn login_limiter() -> &'static RateLimiter {
    static LIMITER: OnceLock<RateLimiter> = OnceLock::new();
    LIMITER.get_or_init(|| RateLimiter::new(LOGIN_MAX_ATTEMPTS, LOGIN_WINDOW))
}

/// Key for the registration budget: IP plus normalized email.
pub fn register_key(ip: &str, email: &str) -> String {
    format!(
        "register:{}:{}",
        ip.trim(),
        email.trim().to_ascii_lowercase()
    )
}

/// Process-wide registration limiter (3 attempts / 15 min).
pub fn register_limiter() -> &'static RateLimiter {
    static LIMITER: OnceLock<RateLimiter> = OnceLock::new();
    LIMITER.get_or_init(|| RateLimiter::new(REGISTER_MAX_ATTEMPTS, REGISTER_WINDOW))
}

/// Process-wide API key limiter (600 requests / min).
pub fn api_limiter() -> &'static RateLimiter {
    static LIMITER: OnceLock<RateLimiter> = OnceLock::new();
    LIMITER.get_or_init(|| RateLimiter::new(API_MAX_REQUESTS, API_WINDOW))
}

/// Empties both process-wide limiters. Tests only.
pub fn reset_all_limiters() {
    login_limiter().reset_all();
    register_limiter().reset_all();
    api_limiter().reset_all();
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: Duration = Duration::from_secs(60);

    /// Three attempts per ten minutes: fast to reason about, same semantics.
    fn limiter() -> RateLimiter {
        RateLimiter::new(3, Duration::from_secs(600))
    }

    #[test]
    fn allows_up_to_the_limit_and_then_rejects() {
        let limiter = limiter();
        let start = Instant::now();

        for attempt in 0..3 {
            assert!(
                limiter
                    .check_at("k", start + Duration::from_secs(attempt))
                    .is_ok(),
                "el intento {attempt} está dentro del presupuesto"
            );
        }

        let rejected = limiter
            .check_at("k", start + Duration::from_secs(3))
            .expect_err("el cuarto intento agota el presupuesto");

        assert_eq!(
            rejected.retry_after(),
            Duration::from_secs(597),
            "espera hasta que el intento más antiguo salga de la ventana"
        );
        assert_eq!(rejected.retry_after_secs(), 597);
    }

    #[test]
    fn the_window_slides_instead_of_resetting() {
        let limiter = limiter();
        let start = Instant::now();

        for _ in 0..3 {
            assert!(limiter.check_at("k", start).is_ok());
        }

        // One second before the window ends: still full.
        assert!(
            limiter
                .check_at("k", start + Duration::from_secs(599))
                .is_err()
        );

        // Exactly at the window: the three attempts from `start` are out.
        assert!(
            limiter
                .check_at("k", start + Duration::from_secs(600))
                .is_ok(),
            "al cumplirse la ventana se libera el presupuesto"
        );
    }

    #[test]
    fn attempts_are_forgotten_one_by_one() {
        let limiter = limiter();
        let start = Instant::now();

        for attempt in 0..3 {
            assert!(
                limiter
                    .check_at("k", start + Duration::from_secs(attempt * 100))
                    .is_ok()
            );
        }

        // t=600: the one at t=0 died, the ones at 100 and 200 are alive.
        assert!(
            limiter
                .check_at("k", start + Duration::from_secs(600))
                .is_ok()
        );
        // t=601: 100/200/600 = 3 again, so no room.
        assert!(
            limiter
                .check_at("k", start + Duration::from_secs(601))
                .is_err()
        );
        // t=801: 200 leaves (601 is exactly one window old? 801-200=601 > 600),
        // so the queue is [600] and there is room.
        assert!(
            limiter
                .check_at("k", start + Duration::from_secs(801))
                .is_ok()
        );
    }

    #[test]
    fn retry_after_is_never_zero_seconds() {
        let limiter = RateLimiter::new(1, Duration::from_millis(500));
        let start = Instant::now();

        assert!(limiter.check_at("k", start).is_ok());
        let rejected = limiter
            .check_at("k", start + Duration::from_millis(1))
            .expect_err("segundo intento rechazado");

        assert!(rejected.retry_after() < Duration::from_secs(1));
        assert_eq!(
            rejected.retry_after_secs(),
            1,
            "Retry-After nunca invita a reintentar dentro de la ventana"
        );
    }

    #[test]
    fn distinct_keys_do_not_share_a_budget() {
        let limiter = limiter();
        let start = Instant::now();

        for _ in 0..3 {
            assert!(limiter.check_at("a", start).is_ok());
        }
        assert!(limiter.check_at("a", start).is_err());
        assert!(
            limiter.check_at("b", start).is_ok(),
            "otra IP u otro email tienen su propio presupuesto"
        );
    }

    #[test]
    fn reset_gives_the_key_its_budget_back() {
        let limiter = limiter();
        let start = Instant::now();

        for _ in 0..3 {
            assert!(limiter.check_at("k", start).is_ok());
        }
        assert!(limiter.check_at("k", start).is_err());

        limiter.reset("k");
        assert!(limiter.check_at("k", start).is_ok());
    }

    #[test]
    fn the_lazy_sweep_forgets_abandoned_keys() {
        let limiter = limiter();
        let start = Instant::now();

        // One attempt per key, all of them long dead.
        for index in 0..SWEEP_EVERY - 1 {
            assert!(limiter.check_at(&format!("k{index}"), start).is_ok());
        }
        assert_eq!(limiter.tracked_keys() as u64, SWEEP_EVERY - 1);

        // The decision that triggers the sweep also adds its own key.
        let later = start + Duration::from_secs(601);
        assert!(limiter.check_at("fresh", later).is_ok());
        assert_eq!(
            limiter.tracked_keys(),
            1,
            "las claves sin intentos vivos se olvidan"
        );
    }

    #[test]
    fn login_keys_normalize_the_email_and_keep_the_ip() {
        assert_eq!(
            login_key(" 203.0.113.7 ", " Admin@Example.COM "),
            "login:203.0.113.7:admin@example.com"
        );
        assert_ne!(
            login_key("203.0.113.7", "a@example.com"),
            login_key("203.0.113.8", "a@example.com"),
            "el mismo email desde otra IP es otro presupuesto"
        );
        assert_eq!(api_key_key("crm_live_a1b2c3"), "api:crm_live_a1b2c3");
    }

    #[test]
    fn debug_does_not_print_the_keys() {
        let limiter = limiter();
        let start = Instant::now();
        assert!(
            limiter
                .check_at("login:10.0.0.1:ana@example.com", start)
                .is_ok()
        );

        let rendered = format!("{limiter:?}");
        assert!(!rendered.contains("ana@example.com"), "{rendered}");
        assert!(rendered.contains("tracked_keys"), "{rendered}");
    }

    #[test]
    fn the_process_limiters_are_the_documented_budgets() {
        assert_eq!(login_limiter().limit(), LOGIN_MAX_ATTEMPTS);
        assert_eq!(login_limiter().window(), LOGIN_WINDOW);
        assert_eq!(api_limiter().limit(), API_MAX_REQUESTS);
        assert_eq!(api_limiter().window(), MINUTE);
    }

    #[test]
    fn zero_limit_rejects_everything() {
        let limiter = RateLimiter::new(0, MINUTE);
        assert!(limiter.check("k").is_err());
    }
}
