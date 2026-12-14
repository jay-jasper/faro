# Problem s04: Cache-Aside Profile Lookup Service

## Goal
Implement an async cache-aside profile lookup service that reads from a `Cache` capability first, falls back to a `ProfileRepo` capability on cache miss, and backfills the cache before returning.

## Behavior Requirements
- `StoreErr` has variants `NotFound` and `BackendDown`.
- `Profile` has `pub id: u64` and `pub tier: u32`.
- `Cache` capability defines:
  - `fn get_profile(self, id: u64) -> Option<Profile> uses [Async]`
  - `fn put_profile(inout self, p: Profile) uses [Async]`
- `ProfileRepo` capability defines:
  - `fn fetch_profile(self, id: u64) -> Profile ! StoreErr uses [Async]`
- `load_profile(id) -> Profile ! StoreErr uses [Async, Cache, ProfileRepo]`:
  - Call `Cache.get_profile(id).await`.
  - If `Some(p)`, return `p` immediately without calling `ProfileRepo`.
  - If `None`, call `let p = ProfileRepo.fetch_profile(id).await?`.
  - Populate cache via `Cache.put_profile(p).await`, then return `p`.

## Faro API Contract
```faro
pub enum StoreErr {
    NotFound,
    BackendDown,
}

pub struct Profile {
    pub id: u64,
    pub tier: u32,
}

pub cap Cache {
    fn get_profile(self, id: u64) -> Option<Profile> uses [Async]
    fn put_profile(inout self, p: Profile) uses [Async]
}

pub cap ProfileRepo {
    fn fetch_profile(self, id: u64) -> Profile ! StoreErr uses [Async]
}

pub fn load_profile(id: u64) -> Profile ! StoreErr uses [Async, Cache, ProfileRepo]
```

## Rust / Zig Baseline Notes
- **Rust**: Define `Cache` and `ProfileRepo` traits and pass `(&mut C, &R)` to `load_profile`.
- **Zig**: Pass cache and repo interfaces (`*Cache`, `*ProfileRepo`) and return `StoreErr!Profile`.
