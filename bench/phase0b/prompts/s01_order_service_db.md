# Problem s01: Order Service with Capability DB

## Goal
Implement an async order placement service over an abstract `Db` capability that validates order requests, maps `DbErr.NotFound` to a domain `OrderErr.UserNotFound`, and propagates other database errors.

## Behavior Requirements
- `DbErr` has variants `NotFound`, `Timeout`, `Conflict`.
- `OrderErr` has variants `UserNotFound`, `InvalidAmount`, `InactiveUser`.
- `User` has `pub id: u64` and `pub active: bool`.
- `OrderReq` has `pub user_id: u64` and `pub amount_cents: u64`.
- `OrderId` has `pub raw: u64`.
- `Db` capability defines:
  - `fn find_user(self, id: u64) -> User ! DbErr uses [Alloc, Async]`
  - `fn insert_order(self, user_id: u64, amount_cents: u64) -> OrderId ! DbErr uses [Alloc, Async]`
- `OrderBackend` is a capability alias `[Alloc, Async, Db]`.
- `place_order(req)`:
  - If `req.amount_cents == 0`, fail with `OrderErr.InvalidAmount` without calling `Db`.
  - Call `Db.find_user(req.user_id).await`:
    - If `Err(DbErr.NotFound)`, fail with `OrderErr.UserNotFound`.
    - If `Err(e)` for any other `DbErr`, propagate `fail e`.
    - If `Ok(u)` and `!u.active`, fail with `OrderErr.InactiveUser`.
  - Otherwise call and return `Db.insert_order(u.id, req.amount_cents).await?`.

## Faro API Contract
```faro
pub enum DbErr {
    NotFound,
    Timeout,
    Conflict,
}

pub enum OrderErr {
    UserNotFound,
    InvalidAmount,
    InactiveUser,
}

pub struct User {
    pub id: u64,
    pub active: bool,
}

pub struct OrderReq {
    pub user_id: u64,
    pub amount_cents: u64,
}

pub struct OrderId {
    pub raw: u64,
}

pub cap Db {
    fn find_user(self, id: u64) -> User ! DbErr uses [Alloc, Async]
    fn insert_order(self, user_id: u64, amount_cents: u64) -> OrderId ! DbErr uses [Alloc, Async]
}

pub cap OrderBackend = [Alloc, Async, Db]

pub fn place_order(req: OrderReq) -> OrderId ! OrderErr | DbErr uses [OrderBackend]
```

## Rust / Zig Baseline Notes
- **Rust**: Define `pub trait Db` (async or synchronous mockable trait), a combined `PlaceOrderErr` enum (`Order(OrderErr) | Db(DbErr)`), and `place_order<D: Db>(db: &D, req: OrderReq)`.
- **Zig**: Pass a generic or vtable `db` context (`anytype` or interface struct) returning `PlaceOrderErr!OrderId`.
