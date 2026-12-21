use solution::*;

struct FakeClock {
    t: u64,
}

impl Clock for FakeClock {
    fn now(&self) -> u64 {
        self.t
    }
}

#[test]
fn test_rate_window_invalid_config_and_quota_enforcement() {
    let clk = FakeClock { t: 1000 };
    assert_eq!(RateWindow::new(&clk, 0, 100), Err(RateErr::InvalidConfig));
    assert_eq!(RateWindow::new(&clk, 10, 0), Err(RateErr::InvalidConfig));

    let mut rw = RateWindow::new(&clk, 10, 500).expect("valid config");
    assert_eq!(rw.window_start, 1000);

    let rem1 = rw.allow(&clk, 6);
    assert_eq!(rem1, Ok(4));
    assert_eq!(rw.used, 6);
    assert!(rw.used <= rw.limit);
    assert_eq!(rem1.unwrap(), rw.limit - rw.used);

    assert_eq!(rw.allow(&clk, 5), Err(RateErr::Exceeded));
    assert_eq!(rw.used, 6);
    assert_eq!(rw.window_start, 1000);

    // Overflowing cost must also fail safely without mutating state
    assert_eq!(rw.allow(&clk, u64::MAX), Err(RateErr::Exceeded));
    assert_eq!(rw.used, 6);
    assert_eq!(rw.window_start, 1000);

    let rem2 = rw.allow(&clk, 4);
    assert_eq!(rem2, Ok(0));
    assert_eq!(rw.used, 10);
    assert!(rw.used <= rw.limit);
}

#[test]
fn test_rate_window_resets_at_boundary_and_rejects_oversized_cost() {
    let mut rw = RateWindow::new(&FakeClock { t: 1000 }, 5, 100).expect("valid config");

    let clk_before = FakeClock { t: 1099 };
    assert_eq!(rw.allow(&clk_before, 5), Ok(0));
    assert_eq!(rw.allow(&clk_before, 1), Err(RateErr::Exceeded));
    assert_eq!(rw.used, 5);
    assert_eq!(rw.window_start, 1000);

    let clk_at = FakeClock { t: 1100 };
    assert_eq!(rw.allow(&clk_at, 6), Err(RateErr::Exceeded));
    assert_eq!(rw.used, 5);
    assert_eq!(rw.window_start, 1000);

    assert_eq!(rw.allow(&clk_at, 2), Ok(3));
    assert_eq!(rw.used, 2);
    assert_eq!(rw.window_start, 1100);
    assert!(rw.used <= rw.limit);
}
