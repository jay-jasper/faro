# Problem a07: Verified Interval Overlap and Sorted Merge

## Goal
Implement verified half-open interval overlap detection and sorted interval merging with design-by-contract preconditions and postconditions.

## Behavior Requirements
- `Interval` represents a half-open integer interval `[start, end)` with `pub start: i64` and `pub end: i64`.
- `intervals_overlap(a, b)`:
  - Requires `a.start <= a.end && b.start <= b.end`.
  - Returns `true` iff `a.start < b.end && b.start < a.end`. (Touching endpoints like `[0, 5)` and `[5, 10)` do **not** overlap.)
- `merge_sorted_intervals(xs)`:
  - Requires every interval in `xs` to be well-formed (`start <= end`) and `xs` to be sorted in non-decreasing order of `start`.
  - Merges overlapping or adjacent (`prev.end >= cur.start`) intervals into minimal disjoint intervals in ascending order.
  - Preserves empty input (returns empty `Vec<Interval>`).
  - Ensures `result.len() <= xs.len()`.

## Faro API Contract
```faro
pub struct Interval {
    pub start: i64,
    pub end: i64,
}

pub fn intervals_overlap(a: Interval, b: Interval) -> bool
contract {
    require a.start <= a.end && b.start <= b.end
    ensure result == (a.start < b.end && b.start < a.end)
}

pub fn merge_sorted_intervals(xs: Slice<Interval>) -> Vec<Interval> uses [Alloc]
contract {
    require forall(0..xs.len(), |i| xs[i].start <= xs[i].end)
    require forall(1..xs.len(), |i| xs[i - 1].start <= xs[i].start)
    ensure result.len() <= xs.len()
}
```

## Rust / Zig Baseline Notes
- **Rust**: Implement `intervals_overlap(a: Interval, b: Interval) -> bool` and `merge_sorted_intervals(xs: &[Interval]) -> Vec<Interval>` with `debug_assert!` contract checks.
- **Zig**: Implement `intervalsOverlap` and `mergeSortedIntervals(allocator, xs: []const Interval) ![]Interval`.
