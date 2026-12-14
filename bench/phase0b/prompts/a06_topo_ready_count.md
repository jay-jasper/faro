# Problem a06: Deterministic DAG Topological Sort

## Goal
Implement deterministic Kahn's topological sorting for a directed graph with `node_count` vertices (`0..node_count`), reporting out-of-range vertex indices or cycles.

## Behavior Requirements
- `DagErr` has variants `OutOfRange` and `CycleDetected`.
- `Edge` has `pub from: usize` and `pub to: usize` representing a directed dependency `from -> to` (`from` must appear before `to` in the output).
- `topo_sort(node_count, edges)`:
  - Validate every edge in `edges`: if `e.from >= node_count || e.to >= node_count`, fail with `DagErr.OutOfRange`.
  - Compute initial in-degree for every node `0..node_count`. (Parallel duplicate edges each contribute `+1` in-degree; self-loops `u -> u` count as a cycle.)
  - At each step, pick the **smallest** node index `u` in `0..node_count` that has not yet been emitted and currently has `in_degree[u] == 0`.
  - Append `u` to the output `Vec<usize>`, mark `u` emitted, and decrement `in_degree[v]` for every edge `u -> v`.
  - If fewer than `node_count` nodes can be emitted, fail with `DagErr.CycleDetected`.
  - Otherwise return the `Vec<usize>` of length `node_count`.

## Faro API Contract
```faro
pub enum DagErr {
    OutOfRange,
    CycleDetected,
}

pub struct Edge {
    pub from: usize,
    pub to: usize,
}

pub fn topo_sort(node_count: usize, edges: Slice<Edge>) -> Vec<usize> ! DagErr uses [Alloc]
```

## Rust / Zig Baseline Notes
- **Rust**: Pick the lowest-index ready node deterministically (or use `BinaryHeap<Reverse<usize>>`) and return `Result<Vec<usize>, DagErr>`.
- **Zig**: Use `std.mem.Allocator` to track `in_degree` and `visited` arrays, scan or use a min-heap for the smallest ready index, and return `DagErr![]usize`.
