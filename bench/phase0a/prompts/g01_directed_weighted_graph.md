# Problem g01: Directed Weighted Graph

## Goal
Implement a directed weighted graph stored in `Store<GraphNode>` using generational `Handle<GraphNode>` references, supporting cyclic graphs without `unsafe` or reference cycles.

## Behavior Requirements
- `add_node(store, label)` inserts a new `GraphNode` with `label` and an empty `edges` vector, returning its `Handle<GraphNode>`.
- `add_edge(store, from, to, weight)` verifies both `from` and `to` exist in `store` (`store.contains(from) && store.contains(to)`). If both exist (even if `from == to`, allowing self-loops), appends an `Edge` with `to` and `weight` to `from`'s `edges` and returns `true`; otherwise returns `false`.
- `total_neighbor_weight(store, h)` looks up `h` in `store`; if missing returns `0`, otherwise returns the sum of `edge.weight` across all outgoing edges of `h`.
- `has_outgoing(store, h)` returns `true` if `h` exists in `store` and has at least one outgoing edge, `false` otherwise.

## Constraints
- **Use `Store<T>` and `Handle<T>`**: Do not build raw pointer graphs or index arrays with sentinel `-1` integers.
- **Respect exclusivity**: Never hold two simultaneous mutable borrows into `store`.
- **No `unsafe`**.

## Faro API Contract
```faro
pub struct Edge {
    pub to: Handle<GraphNode>,
    pub weight: u64,
}

pub struct GraphNode {
    pub label: u64,
    pub edges: Vec<Edge>,
}

pub fn add_node(inout store: Store<GraphNode>, label: u64) -> Handle<GraphNode> uses [Alloc]

pub fn add_edge(inout store: Store<GraphNode>, from: Handle<GraphNode>, to: Handle<GraphNode>, weight: u64) -> bool uses [Alloc]

pub fn total_neighbor_weight(store: Store<GraphNode>, h: Handle<GraphNode>) -> u64

pub fn has_outgoing(store: Store<GraphNode>, h: Handle<GraphNode>) -> bool
```

## Rust API Contract
Uses `faro_rust_baseline::{Handle, Store}`:
```rust
use faro_rust_baseline::{Handle, Store};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Edge {
    pub to: Handle<GraphNode>,
    pub weight: u64,
}

#[derive(Debug, Clone)]
pub struct GraphNode {
    pub label: u64,
    pub edges: Vec<Edge>,
}

pub fn add_node(store: &mut Store<GraphNode>, label: u64) -> Handle<GraphNode>

pub fn add_edge(store: &mut Store<GraphNode>, from: Handle<GraphNode>, to: Handle<GraphNode>, weight: u64) -> bool

pub fn total_neighbor_weight(store: &Store<GraphNode>, h: Handle<GraphNode>) -> u64

pub fn has_outgoing(store: &Store<GraphNode>, h: Handle<GraphNode>) -> bool
```
