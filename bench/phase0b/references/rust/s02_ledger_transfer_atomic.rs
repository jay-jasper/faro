#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferErr {
    SameAccount,
    ZeroAmount,
    Frozen,
    Insufficient,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Account {
    pub id: u64,
    pub balance: u64,
    pub frozen: bool,
    pub updated_at: u64,
}

pub trait Clock {
    fn now(&self) -> u64;
}

impl<F: Fn() -> u64> Clock for F {
    fn now(&self) -> u64 {
        self()
    }
}

pub fn transfer<C: Clock + ?Sized>(
    clock: &C,
    from_acc: &mut Account,
    to_acc: &mut Account,
    amount: u64,
) -> Result<(u64, u64), TransferErr> {
    if from_acc.id == to_acc.id {
        return Err(TransferErr::SameAccount);
    }
    if amount == 0 {
        return Err(TransferErr::ZeroAmount);
    }
    if from_acc.frozen || to_acc.frozen {
        return Err(TransferErr::Frozen);
    }
    if from_acc.balance < amount {
        return Err(TransferErr::Insufficient);
    }

    let now = clock.now();
    from_acc.balance -= amount;
    to_acc.balance += amount;
    from_acc.updated_at = now;
    to_acc.updated_at = now;
    Ok((from_acc.balance, to_acc.balance))
}
