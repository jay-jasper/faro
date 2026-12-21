use solution::*;

struct FakeWorker {
    fail_on_id: Option<u64>,
}

impl WorkerApi for FakeWorker {
    fn fetch_part(&self, id: u64) -> Result<u64, FanoutErr> {
        if self.fail_on_id == Some(id) {
            return Err(FanoutErr::WorkerFailed);
        }
        Ok(id * 10)
    }
}

#[test]
fn test_fanout_sum_aggregates_parts_with_scale_and_empty_slice() {
    let worker = FakeWorker { fail_on_id: None };
    assert_eq!(fanout_sum(&worker, &[], 5), Ok(0));

    let ids = [1, 2, 4];
    // raw_sum = 10 + 20 + 40 = 70, bonus = 5 * 3 = 15
    assert_eq!(fanout_sum(&worker, &ids, 5), Ok(85));
}

#[test]
fn test_fanout_sum_propagates_worker_failure() {
    let worker = FakeWorker { fail_on_id: Some(2) };
    let ids = [1, 2, 3];
    assert_eq!(
        fanout_sum(&worker, &ids, 5),
        Err(FanoutErr::WorkerFailed)
    );
}
