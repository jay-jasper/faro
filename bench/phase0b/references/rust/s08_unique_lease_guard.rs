use std::cell::RefCell;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeaseErr {
    AcquireFailed,
    StepFailed,
}

pub trait LeaseLog {
    fn record_release(&mut self, id: u64);
}

#[derive(Debug, PartialEq, Eq)]
pub struct ResourceLease {
    pub id: u64,
}

impl ResourceLease {
    pub fn acquire(id: u64) -> Result<Self, LeaseErr> {
        if id == 0 {
            return Err(LeaseErr::AcquireFailed);
        }
        Ok(Self { id })
    }

    pub fn discard<L: LeaseLog + ?Sized>(self, log: &mut L) {
        log.record_release(self.id);
    }
}

struct LeaseGuard<'a, 'b, L: LeaseLog + ?Sized> {
    lease: Option<ResourceLease>,
    log: &'a RefCell<&'b mut L>,
}

impl<'a, 'b, L: LeaseLog + ?Sized> LeaseGuard<'a, 'b, L> {
    fn new(lease: ResourceLease, log: &'a RefCell<&'b mut L>) -> Self {
        Self {
            lease: Some(lease),
            log,
        }
    }

    fn release(&mut self) {
        if let Some(lease) = self.lease.take() {
            let mut log = self.log.borrow_mut();
            lease.discard(&mut **log);
        }
    }

    fn discard(mut self) {
        self.release();
    }
}

impl<'a, 'b, L: LeaseLog + ?Sized> Drop for LeaseGuard<'a, 'b, L> {
    fn drop(&mut self) {
        self.release();
    }
}

pub fn with_two_leases<L: LeaseLog + ?Sized>(
    log: &mut L,
    id1: u64,
    id2: u64,
    fail_step: bool,
) -> Result<u64, LeaseErr> {
    let log_cell = RefCell::new(log);
    let l1 = LeaseGuard::new(ResourceLease::acquire(id1)?, &log_cell);
    let l2 = LeaseGuard::new(ResourceLease::acquire(id2)?, &log_cell);
    if fail_step {
        return Err(LeaseErr::StepFailed);
    }
    l2.discard();
    l1.discard();
    Ok(id1 + id2)
}
