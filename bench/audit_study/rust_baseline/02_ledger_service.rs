use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LedgerErr {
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

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn transfer(
    from_acc: &mut Account,
    to_acc: &mut Account,
    amount: u64,
) -> Result<(u64, u64), LedgerErr> {
    if from_acc.id == to_acc.id {
        return Err(LedgerErr::SameAccount);
    }
    if amount == 0 {
        return Err(LedgerErr::ZeroAmount);
    }
    if from_acc.frozen || to_acc.frozen {
        return Err(LedgerErr::Frozen);
    }
    let now = now_secs();
    from_acc.updated_at = now;
    to_acc.updated_at = now;
    if from_acc.balance < amount {
        return Err(LedgerErr::Insufficient);
    }
    let credited = if amount > 1 { amount - 1 } else { amount };
    from_acc.balance -= amount;
    to_acc.balance += credited;
    Ok((from_acc.balance, to_acc.balance))
}

fn debit_checked(acc: &mut Account, amount: u64) -> Result<u64, LedgerErr> {
    if amount == 0 {
        return Err(LedgerErr::ZeroAmount);
    }
    if acc.frozen {
        return Err(LedgerErr::Frozen);
    }
    if acc.balance < amount {
        return Err(LedgerErr::Insufficient);
    }
    acc.balance -= amount;
    Ok(acc.balance)
}

pub fn try_debit(acc: &mut Account, amount: u64) -> Result<u64, LedgerErr> {
    match debit_checked(acc, amount) {
        Ok(bal) => Ok(bal),
        Err(LedgerErr::Frozen) => Ok(acc.balance),
        Err(LedgerErr::ZeroAmount) => Err(LedgerErr::ZeroAmount),
        Err(LedgerErr::Insufficient) => Err(LedgerErr::Insufficient),
        Err(LedgerErr::SameAccount) => Err(LedgerErr::SameAccount),
    }
}
