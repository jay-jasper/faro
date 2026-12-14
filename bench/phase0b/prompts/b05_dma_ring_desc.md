# Problem b05: DMA Descriptor Ring Doorbell

## Goal
Implement a memory-mapped DMA transmit descriptor ring controller that initializes ring base/length registers and advances the hardware tail doorbell while checking for ring-full conditions against the hardware head pointer.

## Behavior Requirements
- `DmaRingRegs` is a C-layout (`@repr(C)`) register block of size 16 bytes:
  - Offset 0: `ring_base` (`Volatile<u32>`).
  - Offset 4: `ring_len` (`Volatile<u32>`).
  - Offset 8: `tail` (`Volatile<u32>`), software-written producer index.
  - Offset 12: `head` (`Volatile<u32>`), hardware-updated consumer index.
- `DmaErr` has variants `RingFull` and `InvalidCap`.
- `DmaTxRing` is `unique` and tracks `regs: Mmio<DmaRingRegs>`, `limit: u32`, and `next_tail: u32`.
- `DmaTxRing.init(base_addr, ring_addr, limit)`:
  - If `limit < 2`, fail with `DmaErr.InvalidCap` before performing MMIO writes.
  - Map `DmaRingRegs` at `base_addr`, write `ring_addr` to `ring_base`, write `limit` to `ring_len`, write `0` to `tail`, and return `DmaTxRing(regs: regs, limit: limit, next_tail: 0)`.
- `submit_one(inout self) -> u32 ! DmaErr`:
  - Read `hw_head = self.regs.head.read()`.
  - Compute `candidate = (self.next_tail + 1) % self.limit`.
  - If `candidate == hw_head`, fail with `DmaErr.RingFull` without modifying `tail` or `self.next_tail`.
  - Otherwise write `candidate` to `self.regs.tail`, update `self.next_tail = candidate`, and return `candidate`.
- `discard(take self)` consumes the unique `DmaTxRing`.

## Faro API Contract
```faro
@repr(C)
pub struct DmaRingRegs {
    pub ring_base: Volatile<u32>,
    pub ring_len: Volatile<u32>,
    pub tail: Volatile<u32>,
    pub head: Volatile<u32>,
}

comptime { assert(size_of(DmaRingRegs) == 16) }

pub enum DmaErr {
    RingFull,
    InvalidCap,
}

pub unique struct DmaTxRing {
    regs: Mmio<DmaRingRegs>,
    limit: u32,
    next_tail: u32,
}

impl DmaTxRing {
    pub fn init(base_addr: usize, ring_addr: u32, limit: u32) -> DmaTxRing ! DmaErr uses [Hardware]
    pub fn submit_one(inout self) -> u32 ! DmaErr uses [Hardware]
    pub fn discard(take self)
}
```

## Rust / Zig Baseline Notes
- **Rust**: Return `Result<Self, DmaErr>` from `init` and `Result<u32, DmaErr>` from `submit_one`, validating `limit >= 2` before touching the MMIO pointer.
- **Zig**: Return `DmaErr!DmaTxRing` and `DmaErr!u32` from `init` and `submitOne` with volatile pointer writes to `DmaRingRegs`.
