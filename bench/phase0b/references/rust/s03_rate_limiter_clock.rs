#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RateErr {
    InvalidConfig,
    Exceeded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateWindow {
    pub limit: u64,
    pub window_ms: u64,
    pub window_start: u64,
    pub used: u64,
}

pub trait Clock {
    fn now(&self) -> u64;
}

impl RateWindow {
    pub fn new<C: Clock + ?Sized>(
        clock: &C,
        limit: u64,
        window_ms: u64,
    ) -> Result<Self, RateErr> {
        if limit == 0 || window_ms == 0 {
            return Err(RateErr::InvalidConfig);
        }
        Ok(Self {
            limit,
            window_ms,
            window_start: clock.now(),
            used: 0,
        })
    }

    pub fn allow<C: Clock + ?Sized>(&mut self, clock: &C, cost: u64) -> Result<u64, RateErr> {
        assert!(cost > 0, "cost must be greater than zero");

        let now = clock.now();
        let expired = now >= self.window_start.saturating_add(self.window_ms);
        let next_start = if expired { now } else { self.window_start };
        let next_used = if expired {
            Some(cost)
        } else {
            self.used.checked_add(cost)
        };

        let Some(next_used) = next_used else {
            return Err(RateErr::Exceeded);
        };
        if next_used > self.limit {
            return Err(RateErr::Exceeded);
        }

        self.window_start = next_start;
        self.used = next_used;
        Ok(self.limit - self.used)
    }
}
