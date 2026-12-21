use solution::*;

struct FakeClock {
    t: u64,
}

impl Clock for FakeClock {
    fn now(&self) -> u64 {
        self.t
    }
}

struct FakeDownstream {
    should_fail: bool,
    calls: u32,
}

impl Downstream for FakeDownstream {
    fn invoke(&mut self, req: u64) -> Result<u64, BreakerErr> {
        self.calls += 1;
        if self.should_fail {
            return Err(BreakerErr::CallFailed);
        }
        Ok(req * 2)
    }
}

#[test]
fn test_circuit_breaker_opens_blocks_during_cooldown_and_reopens_on_halfopen_fail() {
    assert_eq!(CircuitBreaker::new(0, 100), Err(BreakerErr::InvalidConfig));
    assert_eq!(CircuitBreaker::new(2, 0), Err(BreakerErr::InvalidConfig));

    let mut cb = CircuitBreaker::new(2, 50).expect("valid config");
    let mut ds_fail = FakeDownstream {
        should_fail: true,
        calls: 0,
    };

    let clk100 = FakeClock { t: 100 };
    assert_eq!(cb.call(&clk100, &mut ds_fail, 5), Err(BreakerErr::CallFailed));
    assert_eq!(cb.state, BreakerState::Closed);
    assert_eq!(cb.failures, 1);

    assert_eq!(cb.call(&clk100, &mut ds_fail, 5), Err(BreakerErr::CallFailed));
    assert_eq!(cb.state, BreakerState::Open);
    assert_eq!(cb.failures, 2);
    assert_eq!(cb.open_until_ms, 150);
    assert_eq!(ds_fail.calls, 2);

    let clk149 = FakeClock { t: 149 };
    assert_eq!(cb.call(&clk149, &mut ds_fail, 5), Err(BreakerErr::CircuitOpen));
    assert_eq!(cb.state, BreakerState::Open);
    assert_eq!(ds_fail.calls, 2);

    // At cooldown expiry, HalfOpen probe fails -> immediately re-opens with new deadline
    let clk150 = FakeClock { t: 150 };
    assert_eq!(cb.call(&clk150, &mut ds_fail, 5), Err(BreakerErr::CallFailed));
    assert_eq!(cb.state, BreakerState::Open);
    assert_eq!(cb.failures, 3);
    assert_eq!(cb.open_until_ms, 200);
    assert_eq!(ds_fail.calls, 3);
}

#[test]
fn test_circuit_breaker_resets_failures_and_closes_from_halfopen_on_success() {
    let mut cb = CircuitBreaker::new(2, 50).expect("valid config");
    let mut ds_fail = FakeDownstream {
        should_fail: true,
        calls: 0,
    };
    let mut ds_ok = FakeDownstream {
        should_fail: false,
        calls: 0,
    };

    // Partial failure in Closed resets to 0 on success
    assert_eq!(
        cb.call(&FakeClock { t: 10 }, &mut ds_fail, 3),
        Err(BreakerErr::CallFailed)
    );
    assert_eq!(cb.failures, 1);

    assert_eq!(cb.call(&FakeClock { t: 20 }, &mut ds_ok, 3), Ok(6));
    assert_eq!(cb.state, BreakerState::Closed);
    assert_eq!(cb.failures, 0);
    assert_eq!(cb.open_until_ms, 0);

    // Trip to Open, wait cooldown, then HalfOpen probe succeeds -> Closed
    let clk30 = FakeClock { t: 30 };
    assert_eq!(cb.call(&clk30, &mut ds_fail, 1), Err(BreakerErr::CallFailed));
    assert_eq!(cb.call(&clk30, &mut ds_fail, 1), Err(BreakerErr::CallFailed));
    assert_eq!(cb.state, BreakerState::Open);
    assert_eq!(cb.open_until_ms, 80);

    assert_eq!(cb.call(&FakeClock { t: 80 }, &mut ds_ok, 9), Ok(18));
    assert_eq!(cb.state, BreakerState::Closed);
    assert_eq!(cb.failures, 0);
    assert_eq!(cb.open_until_ms, 0);
}
