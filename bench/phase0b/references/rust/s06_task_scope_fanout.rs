use std::thread;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FanoutErr {
    WorkerFailed,
}

pub trait WorkerApi {
    fn fetch_part(&self, id: u64) -> Result<u64, FanoutErr>;
}

pub fn fanout_sum<W: WorkerApi + Sync + ?Sized>(
    worker: &W,
    ids: &[u64],
    scale: u64,
) -> Result<u64, FanoutErr> {
    if ids.is_empty() {
        return Ok(0);
    }

    thread::scope(|s| {
        let worker_handles: Vec<_> = ids
            .iter()
            .copied()
            .map(|id| s.spawn(move || worker.fetch_part(id)))
            .collect();

        let bonus_handle = s.spawn(move || scale * (ids.len() as u64));

        let mut raw_sum: u64 = 0;
        let mut first_err: Option<FanoutErr> = None;

        for handle in worker_handles {
            match handle.join().expect("worker thread panicked") {
                Ok(v) => raw_sum += v,
                Err(e) => {
                    if first_err.is_none() {
                        first_err = Some(e);
                    }
                }
            }
        }

        let bonus = bonus_handle.join().expect("bonus thread panicked");
        match first_err {
            Some(e) => Err(e),
            None => Ok(raw_sum + bonus),
        }
    })
}
