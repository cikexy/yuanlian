use super::{Duration, Instant, Settings};

/// Lower the target on sustained backpressure, and probe upwards slowly.
/// A quiet desktop alone must never reduce the next burst's frame budget.
pub(super) struct Pacing {
    limit: u32,
    base: u32,
    level: usize,
    sampled: Instant,
    busy: Duration,
    stable: Duration,
    pub(super) bitrate: u32,
}

impl Pacing {
    const STEPS: [(u32, u32); 5] = [(100, 100), (72, 85), (50, 67), (34, 50), (20, 33)];

    pub(super) fn new(s: Settings, w: u32, h: u32) -> Self {
        let base = (u64::from(w) * h as u64 * s.fps as u64 * s.quality as u64 / 500)
            .clamp(1_000_000, 80_000_000) as u32;
        Self {
            limit: s.fps,
            base,
            bitrate: base,
            level: 0,
            sampled: Instant::now(),
            busy: Duration::ZERO,
            stable: Duration::ZERO,
        }
    }

    pub(super) fn fps(&self) -> u32 {
        (self.limit * Self::STEPS[self.level].1 / 100)
            .max(12)
            .min(self.limit)
    }

    pub(super) fn observe(&mut self, now: Instant, queued: usize, capacity: usize) -> Option<u32> {
        let dt = now
            .saturating_duration_since(self.sampled)
            .min(Duration::from_millis(100));
        self.sampled = now;
        if queued >= capacity.div_ceil(2) {
            self.busy += dt;
            self.stable = Duration::ZERO;
            if self.busy < Duration::from_millis(100) || self.level + 1 == Self::STEPS.len() {
                return None;
            }
            self.level += 1;
        } else {
            self.busy = self.busy.saturating_sub(dt);
            if queued > 1 {
                self.stable = Duration::ZERO;
                return None;
            }
            self.stable += dt;
            if self.stable < Duration::from_secs(2) || self.level == 0 {
                return None;
            }
            self.level -= 1;
        }
        self.busy = Duration::ZERO;
        self.stable = Duration::ZERO;
        Some(((self.base as u64 * Self::STEPS[self.level].0 as u64 / 100) as u32).max(500_000))
    }
}

#[test]
fn pressure_throttles_and_empty_queue_recovers() {
    let mut p = Pacing::new(
        Settings {
            display: 0,
            width: 1920,
            fps: 60,
            quality: 70,
            capture_cursor: false,
        },
        1920,
        1080,
    );
    let mut now = p.sampled;
    let mut tick = |p: &mut Pacing, queued| {
        now += Duration::from_millis(50);
        p.observe(now, queued, 4)
    };
    assert_eq!(tick(&mut p, 3), None);
    assert_eq!(tick(&mut p, 0), None);
    assert_eq!(p.fps(), 60);
    for _ in 0..10 {
        tick(&mut p, 4);
    }
    assert_eq!(p.fps(), 19);
    for _ in 0..39 {
        assert_eq!(tick(&mut p, 0), None);
    }
    assert!(tick(&mut p, 0).unwrap() < p.base);
    for _ in 0..120 {
        tick(&mut p, 0);
    }
    assert_eq!(p.fps(), 60);
}
