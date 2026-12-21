#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BreakerState {
    Closed,
    Open,
    HalfOpen,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BreakerErr {
    CircuitOpen,
    CallFailed,
    InvalidConfig,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CircuitBreaker {
    pub state: BreakerState,
    pub failures: u32,
    pub failure_threshold: u32,
    pub open_until_ms: u64,
    pub cooldown_ms: u64,
}

pub trait Clock {
    fn now(&self) -> u64;
}

pub trait Downstream {
    fn invoke(&mut self, req: u64) -> Result<u64, BreakerErr>;
}

impl CircuitBreaker {
    pub fn new(failure_threshold: u32, cooldown_ms: u64) -> Result<Self, BreakerErr> {
        if failure_threshold == 0 || cooldown_ms == 0 {
            return Err(BreakerErr::InvalidConfig);
        }
        Ok(Self {
            state: BreakerState::Closed,
            failures: 0,
            failure_threshold,
            open_until_ms: 0,
            cooldown_ms,
        })
    }

    pub fn call<C: Clock + ?Sized, D: Downstream + ?Sized>(
        &mut self,
        clock: &C,
        downstream: &mut D,
        req: u64,
    ) -> Result<u64, BreakerErr> {
        let now = clock.now();
        if self.state == BreakerState::Open {
            if now < self.open_until_ms {
                return Err(BreakerErr::CircuitOpen);
            }
            self.state = BreakerState::HalfOpen;
        }

        match downstream.invoke(req) {
            Ok(v) => {
                self.state = BreakerState::Closed;
                self.failures = 0;
                self.open_until_ms = 0;
                Ok(v)
            }
            Err(_) => {
                let next_failures = self.failures + 1;
                if self.state == BreakerState::HalfOpen || next_failures >= self.failure_threshold {
                    self.state = BreakerState::Open;
                    self.failures = next_failures;
                    self.open_until_ms = now.saturating_add(self.cooldown_ms);
                } else {
                    self.failures = next_failures;
                }
                Err(BreakerErr::CallFailed)
            }
        }
    }
}
