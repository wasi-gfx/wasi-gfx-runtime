//! Polling the wgpu instance.
//!
//! wgpu only fires callbacks when the instance is polled, but this crate never polls by itself. The embedder must poll, or guest calls that wait on those callbacks never complete.

use std::{
    hash::{BuildHasher, RandomState},
    io,
    sync::{
        mpsc::{self, Receiver, RecvTimeoutError},
        Arc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use wgpu_core::instance::Instance;

/// unit-newtype passed to [`PollNotifier::notify`] when runtime asks embedder to poll
#[derive(Debug)]
pub struct PollDevicesRequest(pub(crate) ());

/// Notified each time the instance needs polling. Called from guest host calls, so it must not block.
pub trait PollNotifier: Send + Sync {
    fn notify(&self, request: PollDevicesRequest);
}

impl<F: Fn(PollDevicesRequest) + Send + Sync> PollNotifier for F {
    fn notify(&self, request: PollDevicesRequest) {
        self(request)
    }
}

/// A [`PollNotifier`] that sends requests on a [`std::sync::mpsc`] channel.
#[derive(Clone, Debug)]
pub struct MpscPollNotifier(pub std::sync::mpsc::Sender<PollDevicesRequest>);

impl PollNotifier for MpscPollNotifier {
    fn notify(&self, request: PollDevicesRequest) {
        // A dropped receiver means the embedder polls without being told.
        let _ = self.0.send(request);
    }
}

/// Settings for [`poll_devices_loop`].
///
/// While GPU work is in flight, the loop checks on it, naps, and checks again. The longer it has waited, the longer it naps, so work that takes long doesn't keep a CPU core busy.
///
/// For anything these settings can't express, write your own loop using [`PollNotifier`].
///
/// # Presets
///
/// The presets, and [`Default`], say what to optimize for, not exact settings. Their values may change in any release. If you depend on specific timings, set every field yourself.
///
/// From fastest response to least CPU use: [`spin`](Self::spin), [`ultra_aggressive`](Self::ultra_aggressive), [`aggressive`](Self::aggressive), [`balanced`](Self::balanced), [`relaxed`](Self::relaxed).
///
/// # Windows
///
/// On Windows, naps shorter than 1 ms take at least 1 ms, and up to about 16 ms by default. Spinning isn't affected.
#[derive(Clone, Debug, PartialEq)]
pub struct PollDevicesConfig {
    /// Nap between checks, until backing off. Zero spins.
    pub interval: Duration,
    /// How long to wait before backing off. Restarts on every new request.
    pub backoff_after: Duration,
    /// Once backing off, how long to nap, as a fraction of the time waited since `backoff_after`. With 0.01, naps are 10 ms after one second.
    /// Zero turns backoff off.
    pub backoff_ratio: f64,
    /// The longest nap when backing off, before `jitter`.
    pub max_interval: Duration,
    /// Shortens or lengthens each nap by a random amount, up to this fraction of it. With 0.1, naps are 90-110% of their usual length, so they can go over `max_interval`. Useful to keep many runtimes from checking at the same moments.
    /// Zero, which all presets use, turns jitter off.
    pub jitter: f64,
}

impl PollDevicesConfig {
    /// Checks constantly until the work finishes, however long that takes.
    ///
    /// Uses up to one full core while GPU work is in flight, even if the work never finishes.
    /// Like CUDA's [cudaDeviceScheduleSpin](https://docs.nvidia.com/cuda/cuda-runtime-api/cuda_runtime_api/group__CUDART__DEVICE.html#_CPPv418cudaSetDeviceFlagsj), except that CUDA spins every waiting thread, and this spins one thread however many guests are waiting.
    pub fn spin() -> Self {
        Self {
            interval: Duration::ZERO,
            backoff_after: Duration::ZERO,
            backoff_ratio: 0.0,
            max_interval: Duration::ZERO,
            jitter: 0.0,
        }
    }

    /// Spins at first, like [`spin`](Self::spin), then backs off on long waits.
    pub fn ultra_aggressive() -> Self {
        Self {
            interval: Duration::ZERO,
            ..Self::aggressive()
        }
    }

    /// Starts with very short naps, then backs off on long waits.
    ///
    /// In rudimentary testing on Linux and on macOS, this was within 2% of the speed of spinning, and used <= 10% of a core instead of 40-95%.
    pub fn aggressive() -> Self {
        Self {
            interval: Duration::from_micros(10),
            backoff_after: Duration::from_millis(20),
            backoff_ratio: 0.01,
            max_interval: Duration::from_secs(10),
            jitter: 0.0,
        }
    }

    /// A middle ground between response time and CPU use. Recommended for most apps.
    ///
    /// Starts with short naps, and backs off right away.
    pub fn balanced() -> Self {
        Self {
            interval: Duration::from_micros(100),
            backoff_after: Duration::ZERO,
            backoff_ratio: 0.01,
            max_interval: Duration::from_secs(10),
            jitter: 0.0,
        }
    }

    /// Saves CPU at the cost of slower responses. For apps that rarely wait on GPU results.
    pub fn relaxed() -> Self {
        Self {
            interval: Duration::from_millis(1),
            backoff_after: Duration::ZERO,
            backoff_ratio: 0.05,
            max_interval: Duration::from_secs(10),
            jitter: 0.0,
        }
    }

    /// How long to nap after waiting for `waited`.
    fn nap(&self, waited: Duration) -> Duration {
        let backing_off = waited.saturating_sub(self.backoff_after).as_secs_f64();
        // A negative or NaN ratio turns backoff off. An infinite one is made finite, so it can't turn a zero `backing_off` into NaN.
        let ratio = if self.backoff_ratio.is_nan() {
            0.0
        } else {
            self.backoff_ratio.clamp(0.0, f64::MAX)
        };
        // `try_from` because `Duration` panics on too large values, and we absolutely can't panic on this thread.
        let nap = Duration::try_from_secs_f64(backing_off * ratio)
            .unwrap_or(self.max_interval)
            .min(self.max_interval)
            .max(self.interval);
        if self.jitter == 0.0 {
            return nap;
        }
        let fraction = 1.0 + self.jitter.clamp(0.0, 1.0) * random();
        // Fails if `jitter` is NaN, or the nap gets too long for a `Duration`.
        Duration::try_from_secs_f64(nap.as_secs_f64() * fraction).unwrap_or(nap)
    }
}

impl Default for PollDevicesConfig {
    /// Same as [`PollDevicesConfig::balanced`].
    fn default() -> Self {
        Self::balanced()
    }
}

/// Polls the instance on the current thread until every sender is dropped.
///
/// NOTE: This function blocks the thread.
pub fn poll_devices_loop(
    instance: &Instance,
    requests: Receiver<PollDevicesRequest>,
    config: PollDevicesConfig,
) {
    let mut idle = true;
    let mut failing = false;
    let mut last_request = Instant::now();
    loop {
        // Idle: block until a request. Busy: nap, unless a request arrives. A zero timeout returns without sleeping.
        let received = if idle {
            requests.recv().map_err(|_| RecvTimeoutError::Disconnected)
        } else {
            requests.recv_timeout(config.nap(last_request.elapsed()))
        };
        match received {
            Ok(_) => last_request = Instant::now(),
            Err(RecvTimeoutError::Timeout) => {}
            // Every notifier is gone, so no guest can be waiting on a callback.
            Err(RecvTimeoutError::Disconnected) => return,
        }
        // One poll covers every request that arrived meanwhile.
        if requests.try_iter().count() > 0 {
            last_request = Instant::now();
        }
        idle = match instance.poll_all_devices(false) {
            Ok(all_queues_empty) => {
                failing = false;
                all_queues_empty
            }
            // Work may still be in flight, so keep polling. Log once per run of errors.
            Err(err) => {
                if !failing {
                    log::warn!("polling devices failed: {err}");
                }
                failing = true;
                false
            }
        };
    }
}

/// Creates a new thread with [`std::thread`] and runs [`poll_devices_loop`] on it.
pub fn spawn_poll_devices_thread(
    instance: Arc<Instance>,
    config: PollDevicesConfig,
) -> io::Result<(MpscPollNotifier, JoinHandle<()>)> {
    let (sender, requests) = mpsc::channel();
    let thread = thread::Builder::new()
        .name("wasi-webgpu-poll".into())
        .spawn(move || poll_devices_loop(&instance, requests, config))?;
    Ok((MpscPollNotifier(sender), thread))
}

/// Like [`spawn_poll_devices_thread`], but runs the loop on tokio's blocking thread pool. Panics if called outside a tokio runtime.
#[cfg(feature = "tokio")]
pub fn spawn_poll_devices_tokio_thread(
    instance: Arc<Instance>,
    config: PollDevicesConfig,
) -> (MpscPollNotifier, tokio::task::JoinHandle<()>) {
    let (sender, requests) = mpsc::channel();
    let task = tokio::task::spawn_blocking(move || poll_devices_loop(&instance, requests, config));
    (MpscPollNotifier(sender), task)
}

// utils

/// A random number between -1 and 1.
fn random() -> f64 {
    // Every `RandomState` has different keys, so this avoids a dependency on a random number crate.
    // inspired by https://ibraheem.ca/posts/random-number-generator-in-rust-std/
    RandomState::new().hash_one(()) as f64 / u64::MAX as f64 * 2.0 - 1.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spin_never_naps() {
        let config = PollDevicesConfig::spin();
        for secs in [0, 1, 3600] {
            assert_eq!(config.nap(Duration::from_secs(secs)), Duration::ZERO);
        }
    }

    #[test]
    fn naps_grow_after_backoff_starts_up_to_the_max() {
        let config = PollDevicesConfig {
            interval: Duration::from_micros(10),
            backoff_after: Duration::from_millis(20),
            backoff_ratio: 0.01,
            max_interval: Duration::from_secs(10),
            jitter: 0.0,
        };
        let nap = |waited_ms| config.nap(Duration::from_millis(waited_ms));
        assert_eq!(nap(0), Duration::from_micros(10));
        assert_eq!(nap(20), Duration::from_micros(10));
        assert_eq!(nap(120), Duration::from_millis(1));
        assert_eq!(nap(1_020), Duration::from_millis(10));
        assert_eq!(nap(10_000_000), Duration::from_secs(10));
    }

    #[test]
    fn bad_ratios_do_not_panic() {
        for backoff_ratio in [-1.0, f64::NAN, f64::INFINITY, f64::MAX] {
            let config = PollDevicesConfig {
                backoff_ratio,
                ..PollDevicesConfig::aggressive()
            };
            assert!(config.nap(Duration::from_secs(1)) <= config.max_interval);
        }
    }

    #[test]
    fn negative_and_nan_ratios_turn_backoff_off() {
        for backoff_ratio in [-1.0, f64::NAN] {
            let config = PollDevicesConfig {
                backoff_ratio,
                ..PollDevicesConfig::aggressive()
            };
            assert_eq!(config.nap(Duration::from_secs(3600)), config.interval);
        }
    }

    #[test]
    fn infinite_ratio_waits_for_backoff_after() {
        let config = PollDevicesConfig {
            backoff_ratio: f64::INFINITY,
            ..PollDevicesConfig::aggressive()
        };
        assert_eq!(config.nap(Duration::from_millis(1)), config.interval);
        assert_eq!(config.nap(Duration::from_secs(1)), config.max_interval);
    }

    #[test]
    fn jitter_shortens_and_lengthens_naps() {
        let config = PollDevicesConfig {
            jitter: 0.1,
            ..PollDevicesConfig::balanced()
        };
        // Long enough to reach `max_interval`.
        let waited = Duration::from_secs(10_000);
        let naps: Vec<Duration> = (0..1000).map(|_| config.nap(waited)).collect();
        let allowed = config.max_interval.mul_f64(0.9)..=config.max_interval.mul_f64(1.1);
        assert!(naps.iter().all(|nap| allowed.contains(nap)));
        assert!(naps.iter().any(|nap| *nap < config.max_interval));
        assert!(naps.iter().any(|nap| *nap > config.max_interval));
    }

    #[test]
    fn jitter_does_not_stop_spinning() {
        let config = PollDevicesConfig {
            jitter: 1.0,
            ..PollDevicesConfig::spin()
        };
        assert_eq!(config.nap(Duration::from_secs(1)), Duration::ZERO);
    }

    #[test]
    fn bad_jitter_does_not_panic() {
        for jitter in [-1.0, 2.0, f64::NAN, f64::INFINITY] {
            for max_interval in [Duration::from_secs(10), Duration::MAX] {
                let config = PollDevicesConfig {
                    interval: max_interval,
                    max_interval,
                    jitter,
                    ..PollDevicesConfig::balanced()
                };
                for _ in 0..100 {
                    assert!(config.nap(Duration::ZERO) <= max_interval.saturating_mul(2));
                }
            }
        }
    }

    #[test]
    fn random_varies_between_minus_1_and_1() {
        let values: Vec<f64> = (0..1000).map(|_| random()).collect();
        assert!(values.iter().all(|value| (-1.0..=1.0).contains(value)));
        assert!(values.iter().any(|value| *value < -0.8));
        assert!(values.iter().any(|value| *value > 0.8));
    }
}
