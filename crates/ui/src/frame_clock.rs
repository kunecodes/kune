use std::time::{Duration, Instant};

const MAX_STEP: Duration = Duration::from_millis(1000 / 30);

#[derive(Default)]
pub struct FrameClock {
    now: Duration,
    last: Option<Instant>,
}

impl FrameClock {
    pub fn tick(&mut self) -> Duration {
        let now = Instant::now();
        if let Some(last) = self.last {
            self.now += now.duration_since(last).min(MAX_STEP);
        }
        self.last = Some(now);
        self.now
    }

    pub fn now(&self) -> Duration {
        self.now
    }
}
