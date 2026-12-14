# Problem a01: Verified Binary Search

## Goal
Implement a verified binary search over a sorted `Slice<i64>` with explicit precondition, postcondition, loop invariants, and termination measure (`decreases`).

## Behavior Requirements
- `binary_search(xs, target)` searches a non-decreasingly sorted slice `xs` for `target`.
- Precondition: `xs` is sorted in non-decreasing order (`xs[k - 1] <= xs[k]` for all `1 <= k < xs.len()`).
- If `target` is present in `xs`, return `Some(i)` where `i < xs.len()` and `xs[i] == target`. (If duplicates exist, any valid matching index is accepted.)
- If `target` is absent from `xs`, return `None`.
- Loop invariants must maintain `lo <= hi <= xs.len()`, all elements in `0..lo` are `< target`, and all elements in `hi..xs.len()` are `> target`, with `decreases hi - lo`.

## Faro API Contract
```faro
@verify
pub fn binary_search(xs: Slice<i64>, target: i64) -> Option<usize>
contract {
    require forall(1..xs.len(), |k| xs[k - 1] <= xs[k])
    ensure match result {
        Some(i) => i < xs.len() && xs[i] == target,
        None    => forall(0..xs.len(), |j| xs[j] != target),
    }
}
```

## Rust / Zig Baseline Notes
- **Rust**: Implement `pub fn binary_search(xs: &[i64], target: i64) -> Option<usize>` using overflow-safe midpoint `lo + (hi - lo) / 2` and debug assertions for the precondition/postcondition.
- **Zig**: Implement `pub fn binarySearch(xs: []const i64, target: i64) ?usize` with `lo + (hi - lo) / 2` and `std.debug.assert` checks for sortedness and result correctness.
