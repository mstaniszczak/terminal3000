//! Which device to use, and what to do when it fails.

use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceKind {
    Hardware,
    /// The software rasteriser of Windows.
    Warp,
}

impl DeviceKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Hardware => "hardware",
            Self::Warp => "warp",
        }
    }
}

/// A created device, the kind it is, and why the preferred one was not used.
#[derive(Debug, PartialEq, Eq)]
pub struct Chosen<T, E> {
    pub device: T,
    pub kind: DeviceKind,
    pub fallback: Option<E>,
}

/// Creates the preferred device, or WARP if the hardware one cannot be.
pub fn with_fallback<T, E>(
    preferred: DeviceKind,
    mut create: impl FnMut(DeviceKind) -> Result<T, E>,
) -> Result<Chosen<T, E>, E> {
    match create(preferred) {
        Ok(device) => Ok(Chosen {
            device,
            kind: preferred,
            fallback: None,
        }),
        Err(error) if preferred == DeviceKind::Warp => Err(error),
        Err(error) => Ok(Chosen {
            device: create(DeviceKind::Warp)?,
            kind: DeviceKind::Warp,
            fallback: Some(error),
        }),
    }
}

/// Takes `first`, made with a device of `kind`, unless it failed on hardware:
/// then `warp` gets the failure and makes the same with the software rasteriser.
pub fn retry_on_warp<T, E>(
    kind: DeviceKind,
    first: Result<T, E>,
    warp: impl FnOnce(E) -> Result<T, E>,
) -> Result<T, E> {
    match first {
        Err(error) if kind == DeviceKind::Hardware => warp(error),
        other => other,
    }
}

/// Whether an `HRESULT` means that every GPU object has to be built anew.
pub fn is_device_lost(code: i32) -> bool {
    matches!(
        code as u32,
        // DXGI_ERROR_DEVICE_REMOVED, _HUNG, _RESET, _DRIVER_INTERNAL_ERROR
        // and D2DERR_RECREATE_TARGET.
        0x887A_0005 | 0x887A_0006 | 0x887A_0007 | 0x887A_0020 | 0x8899_000C
    )
}

/// Longest pause between two attempts to get drawing back.
const RETRY_CAP: Duration = Duration::from_secs(30);
/// The pause after the second failure in a row; each further one is four times
/// as long.
const RETRY_FIRST: Duration = Duration::from_millis(250);

/// When to try again after drawing failed. The first failure is retried at
/// once, a failure that repeats ever more rarely, and a device that is rebuilt
/// successfully but keeps failing runs out of its budget.
#[derive(Debug, Default)]
pub struct Retry {
    failures: u32,
    due: Option<Instant>,
    budget: RebuildBudget,
}

impl Retry {
    /// Records a failure at `now` and returns the pause before the next try.
    pub fn failed(&mut self, now: Instant) -> Duration {
        let delay = match self.failures {
            0 if self.budget.allow(now) => Duration::ZERO,
            0 => RETRY_CAP,
            n => RETRY_FIRST
                .saturating_mul(4u32.saturating_pow(n - 1))
                .min(RETRY_CAP),
        };
        self.failures = self.failures.saturating_add(1);
        self.due = now.checked_add(delay);
        delay
    }

    /// A frame reached the screen.
    pub fn succeeded(&mut self) {
        self.failures = 0;
        self.due = None;
    }

    /// The moment to wait for, if it is too early to try at `now`.
    pub fn blocked(&self, now: Instant) -> Option<Instant> {
        self.due.filter(|&due| due > now)
    }

    /// Whether the last attempt failed.
    pub fn failing(&self) -> bool {
        self.failures > 0
    }
}

/// The pause before the next look at a window reported as covered, and its
/// longest value.
const OCCLUDED_FIRST: Duration = Duration::from_millis(250);
const OCCLUDED_CAP: Duration = Duration::from_secs(2);

/// While the system reports that nothing of the window can be seen, nothing is
/// drawn; it is asked again after a growing pause.
#[derive(Debug, Default)]
pub struct Occlusion {
    wait: Option<(Instant, Duration)>,
}

impl Occlusion {
    /// The system reported at `now` that the window cannot be seen.
    pub fn covered(&mut self, now: Instant) {
        let delay = self.wait.map_or(OCCLUDED_FIRST, |(_, delay)| {
            delay.saturating_mul(2).min(OCCLUDED_CAP)
        });
        self.wait = Some((now + delay, delay));
    }

    pub fn clear(&mut self) {
        self.wait = None;
    }

    pub fn active(&self) -> bool {
        self.wait.is_some()
    }

    /// When to ask again.
    pub fn due(&self) -> Option<Instant> {
        self.wait.map(|(due, _)| due)
    }
}

const WINDOW: Duration = Duration::from_secs(60);
const LIMIT: usize = 3;

/// Stops a device that keeps failing from being rebuilt for ever.
#[derive(Debug, Default)]
pub struct RebuildBudget {
    recent: [Option<Instant>; LIMIT],
}

impl RebuildBudget {
    /// Whether a rebuild at `now` is allowed; an allowed one is counted.
    pub fn allow(&mut self, now: Instant) -> bool {
        let free = self
            .recent
            .iter_mut()
            .find(|at| at.is_none_or(|at| now.saturating_duration_since(at) >= WINDOW));
        match free {
            Some(slot) => {
                *slot = Some(now);
                true
            }
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create(broken: &[DeviceKind]) -> impl FnMut(DeviceKind) -> Result<u8, DeviceKind> + '_ {
        |kind| {
            if broken.contains(&kind) {
                Err(kind)
            } else {
                Ok(7)
            }
        }
    }

    #[test]
    fn hardware_falls_back_to_warp() {
        let chosen = with_fallback(DeviceKind::Hardware, create(&[])).expect("works");
        assert_eq!((chosen.kind, chosen.fallback), (DeviceKind::Hardware, None));
        let chosen =
            with_fallback(DeviceKind::Hardware, create(&[DeviceKind::Hardware])).expect("warp");
        assert_eq!(chosen.kind, DeviceKind::Warp);
        assert_eq!(chosen.fallback, Some(DeviceKind::Hardware));
    }

    #[test]
    fn errors_remain_when_nothing_works() {
        let broken = [DeviceKind::Hardware, DeviceKind::Warp];
        assert_eq!(
            with_fallback(DeviceKind::Hardware, create(&broken)),
            Err(DeviceKind::Warp)
        );
        // An explicit WARP never turns into a hardware device.
        assert_eq!(
            with_fallback(DeviceKind::Warp, create(&[DeviceKind::Warp])),
            Err(DeviceKind::Warp)
        );
    }

    #[test]
    fn what_fails_on_hardware_is_tried_again_on_warp() {
        let hardware = DeviceKind::Hardware;
        assert_eq!(retry_on_warp::<u8, u8>(hardware, Ok(1), |_| Ok(2)), Ok(1));
        assert_eq!(retry_on_warp(hardware, Err(7), Ok::<u8, u8>), Ok(7));
        assert_eq!(
            retry_on_warp::<u8, u8>(hardware, Err(7), |_| Err(8)),
            Err(8)
        );
        assert_eq!(
            retry_on_warp::<u8, u8>(DeviceKind::Warp, Err(7), |_| Ok(2)),
            Err(7)
        );
    }

    #[test]
    fn device_loss_is_told_apart_from_other_errors() {
        for code in [0x887A_0005_u32, 0x887A_0007, 0x8899_000C] {
            assert!(is_device_lost(code as i32), "{code:#x}");
        }
        for code in [0_u32, 0x8007_000E, 0x887A_0001] {
            assert!(!is_device_lost(code as i32), "{code:#x}");
        }
    }

    #[test]
    fn retries_start_at_once_and_back_off_to_a_bound() {
        let mut retry = Retry::default();
        let start = Instant::now();
        assert!(!retry.failing());
        assert_eq!(retry.failed(start), Duration::ZERO);
        assert_eq!(retry.blocked(start), None);
        assert!(retry.failing());
        let pauses: Vec<_> = (0..6).map(|_| retry.failed(start)).collect();
        assert_eq!(
            pauses,
            [250, 1000, 4000, 16_000, 30_000, 30_000].map(Duration::from_millis)
        );
        assert_eq!(retry.blocked(start), Some(start + RETRY_CAP));
        assert_eq!(retry.blocked(start + RETRY_CAP), None);
        retry.succeeded();
        assert!(!retry.failing() && retry.blocked(start).is_none());
        for _ in 0..1000 {
            assert!(retry.failed(start) <= RETRY_CAP);
        }
    }

    #[test]
    fn a_device_that_keeps_failing_is_not_rebuilt_for_ever() {
        let mut retry = Retry::default();
        let start = Instant::now();
        for _ in 0..LIMIT {
            assert_eq!(retry.failed(start), Duration::ZERO);
            retry.succeeded();
        }
        assert_eq!(retry.failed(start), RETRY_CAP);
    }

    #[test]
    fn a_covered_window_is_asked_ever_more_rarely() {
        let mut occlusion = Occlusion::default();
        let start = Instant::now();
        assert!(!occlusion.active() && occlusion.due().is_none());
        for expected in [250, 500, 1000, 2000, 2000] {
            occlusion.covered(start);
            assert_eq!(
                occlusion.due(),
                Some(start + Duration::from_millis(expected))
            );
        }
        occlusion.clear();
        assert!(!occlusion.active());
    }

    #[test]
    fn rebuilds_are_limited_per_minute() {
        let mut budget = RebuildBudget::default();
        let start = Instant::now();
        for _ in 0..LIMIT {
            assert!(budget.allow(start));
        }
        assert!(!budget.allow(start + Duration::from_secs(1)));
        assert!(budget.allow(start + WINDOW));
    }
}
