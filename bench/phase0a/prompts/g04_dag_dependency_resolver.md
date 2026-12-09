# Problem g04: DAG Task Dependency Resolver

## Goal
Implement a directed acyclic graph (DAG) of tasks in `Store<TaskNode>` with cycle-checked dependency registration, readiness counting, and dependency-gated completion.

## Behavior Requirements
- `add_task(store, id)` inserts a `TaskNode` with `id`, `done: false`, and empty `deps`, returning its `Handle<TaskNode>`.
- `add_dep(store, task, dep)` registers that `task` depends on `dep`:
  - Return `false` if `task == dep`, or if either `task` or `dep` does not exist in `store`.
  - Check whether `task` is already reachable from `dep` via existing `deps` chains (if so, adding `task -> dep` would form a cycle — return `false`).
  - If `dep` is not already in `task.deps`, push `dep` onto `task.deps`. Return `true` (if already present and acyclic, also return `true`).
- `ready_count(store)` iterates over `store.handles()` and counts how many tasks have `!node.done` and all handles in `node.deps` existing and having `dep_node.done == true`.
- `mark_done(store, task)` checks whether `task` exists in `store` and all its `deps` exist and have `done == true`. If so, sets `task.done = true` and returns `true`; otherwise returns `false`.

## Constraints
- **Use `Store<T>` and `Handle<T>`**.
- **Cycle prevention**: `add_dep` MUST prevent cycles even for multi-hop dependencies (`A -> B -> C`, then `add_dep(C, A)` must return `false`).
- **No `unsafe`**.

## Faro API Contract
```faro
pub struct TaskNode {
    pub id: u64,
    pub done: bool,
    pub deps: Vec<Handle<TaskNode>>,
}

pub fn add_task(inout store: Store<TaskNode>, id: u64) -> Handle<TaskNode> uses [Alloc]

pub fn add_dep(inout store: Store<TaskNode>, task: Handle<TaskNode>, dep: Handle<TaskNode>) -> bool uses [Alloc]

pub fn ready_count(store: Store<TaskNode>) -> usize uses [Alloc]

pub fn mark_done(inout store: Store<TaskNode>, task: Handle<TaskNode>) -> bool
```

## Rust API Contract
Uses `faro_rust_baseline::{Handle, Store}`:
```rust
use faro_rust_baseline::{Handle, Store};

#[derive(Debug, Clone)]
pub struct TaskNode {
    pub id: u64,
    pub done: bool,
    pub deps: Vec<Handle<TaskNode>>,
}

pub fn add_task(store: &mut Store<TaskNode>, id: u64) -> Handle<TaskNode>

pub fn add_dep(store: &mut Store<TaskNode>, task: Handle<TaskNode>, dep: Handle<TaskNode>) -> bool

pub fn ready_count(store: &Store<TaskNode>) -> usize

pub fn mark_done(store: &mut Store<TaskNode>, task: Handle<TaskNode>) -> bool
```
