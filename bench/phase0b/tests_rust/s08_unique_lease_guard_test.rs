use solution::*;

struct FakeLeaseLog {
    released: Vec<u64>,
}

impl FakeLeaseLog {
    fn new() -> Self {
        Self {
            released: Vec::new(),
        }
    }
}

impl LeaseLog for FakeLeaseLog {
    fn record_release(&mut self, id: u64) {
        self.released.push(id);
    }
}

#[test]
fn test_with_two_leases_normal_exit_releases_lifo() {
    let mut log = FakeLeaseLog::new();
    assert_eq!(with_two_leases(&mut log, 10, 20, false), Ok(30));
    assert_eq!(log.released, vec![20, 10]);

    // Direct acquire / discard sanity check
    assert_eq!(ResourceLease::acquire(0), Err(LeaseErr::AcquireFailed));
    let lease = ResourceLease::acquire(99).expect("non-zero id succeeds");
    lease.discard(&mut log);
    assert_eq!(log.released, vec![20, 10, 99]);
}

#[test]
fn test_with_two_leases_unwind_on_step_and_second_acquire_failure() {
    let mut log_step = FakeLeaseLog::new();
    assert_eq!(
        with_two_leases(&mut log_step, 11, 22, true),
        Err(LeaseErr::StepFailed)
    );
    assert_eq!(log_step.released, vec![22, 11]);

    let mut log_acq2 = FakeLeaseLog::new();
    assert_eq!(
        with_two_leases(&mut log_acq2, 11, 0, false),
        Err(LeaseErr::AcquireFailed)
    );
    assert_eq!(log_acq2.released, vec![11]);

    let mut log_acq1 = FakeLeaseLog::new();
    assert_eq!(
        with_two_leases(&mut log_acq1, 0, 22, false),
        Err(LeaseErr::AcquireFailed)
    );
    assert!(log_acq1.released.is_empty());
}
