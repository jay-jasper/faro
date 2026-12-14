# Problem s02: Atomic Ledger Transfer with Rollback Contracts

## Goal
Implement an atomic transfer between two `Account` records using the `Clock` capability, enforcing balance conservation on success (`ensure`) and full state preservation on failure (`onfail`).

## Behavior Requirements
- `TransferErr` has variants `SameAccount`, `ZeroAmount`, `Frozen`, and `Insufficient`.
- `Account` has `pub id: u64`, `pub balance: u64`, `pub frozen: bool`, and `pub updated_at: u64`.
- `transfer(inout from_acc, inout to_acc, amount) -> (u64, u64) ! TransferErr uses [Clock]`:
  - Check all error conditions **before** mutating either account or timestamp:
    - If `from_acc.id == to_acc.id`, fail with `TransferErr.SameAccount`.
    - If `amount == 0`, fail with `TransferErr.ZeroAmount`.
    - If `from_acc.frozen || to_acc.frozen`, fail with `TransferErr.Frozen`.
    - If `from_acc.balance < amount`, fail with `TransferErr.Insufficient`.
  - Otherwise subtract `amount` from `from_acc.balance`, add `amount` to `to_acc.balance`, set both `from_acc.updated_at` and `to_acc.updated_at` to `Clock.now()`, and return `(from_acc.balance, to_acc.balance)`.
  - Postconditions (`ensure`) verify exact balances, conservation of total balance, and returned tuple; failure postconditions (`onfail`) verify neither account's `balance` nor `updated_at` changed.

## Faro API Contract
```faro
pub enum TransferErr {
    SameAccount,
    ZeroAmount,
    Frozen,
    Insufficient,
}

pub struct Account {
    pub id: u64,
    pub balance: u64,
    pub frozen: bool,
    pub updated_at: u64,
}

pub fn transfer(inout from_acc: Account, inout to_acc: Account, amount: u64) -> (u64, u64) ! TransferErr uses [Clock]
contract {
    ensure from_acc.balance == old(from_acc.balance) - amount
    ensure to_acc.balance == old(to_acc.balance) + amount
    ensure from_acc.balance + to_acc.balance == old(from_acc.balance) + old(to_acc.balance)
    ensure result == (from_acc.balance, to_acc.balance)
    onfail from_acc.balance == old(from_acc.balance)
    onfail to_acc.balance == old(to_acc.balance)
    onfail from_acc.updated_at == old(from_acc.updated_at)
    onfail to_acc.updated_at == old(to_acc.updated_at)
}
```

## Rust / Zig Baseline Notes
- **Rust**: Pass a `Clock` trait/closure (`clock: &dyn Fn() -> u64`) and `&mut Account` references, validating all error checks before mutating so failure never leaves partial updates.
- **Zig**: Pass `*Account` pointers and a `clock_now` callback/interface, returning `TransferErr!struct { u64, u64 }`.
