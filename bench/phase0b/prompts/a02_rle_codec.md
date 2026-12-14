# Problem a02: Run-Length Encoding Codec

## Goal
Implement a byte run-length encoder and decoder that compresses consecutive identical bytes into `(byte, count)` runs and validates run counts during decoding.

## Behavior Requirements
- `RleRun` stores `pub byte: u8` and `pub count: u32`.
- `RleErr` has variant `ZeroCount`.
- `rle_encode(data)` scans `data: Slice<u8>` from left to right:
  - Empty input produces an empty `Vec<RleRun>`.
  - Maximal contiguous runs of equal bytes are emitted in order as `RleRun(byte: b, count: len)` where `count >= 1`.
- `rle_decode(runs)` iterates over `runs: Slice<RleRun>`:
  - If any run has `count == 0`, fail with `RleErr.ZeroCount`.
  - Otherwise append `run.byte` `run.count` times into the output `Vec<u8>` and return it.
- Round-trip invariant: `rle_decode(rle_encode(data).as_slice())` equals `data` for all inputs.

## Faro API Contract
```faro
pub struct RleRun {
    pub byte: u8,
    pub count: u32,
}

pub enum RleErr {
    ZeroCount,
}

pub fn rle_encode(data: Slice<u8>) -> Vec<RleRun> uses [Alloc]

pub fn rle_decode(runs: Slice<RleRun>) -> Vec<u8> ! RleErr uses [Alloc]
```

## Rust / Zig Baseline Notes
- **Rust**: Use `&[u8]` / `&[RleRun]` slices and return `Vec<RleRun>` / `Result<Vec<u8>, RleErr>`.
- **Zig**: Accept `std.mem.Allocator`, `[]const u8`, and `[]const RleRun`, returning `[]RleRun` / `RleErr![]u8`.
