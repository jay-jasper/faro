# Problem g05: Entity-Component Scene Graph

## Goal
Implement a hierarchical 1D transform scene graph in `Store<SceneNode>` supporting entity spawning, cycle-safe child attachment, local translation, and world-space X coordinate evaluation.

## Behavior Requirements
- `spawn_entity(store, id, local_x)` inserts `SceneNode(id: id, local_x: local_x, parent: None, children: Vec.new())` and returns its `Handle<SceneNode>`.
- `attach_child(store, parent, child)`:
  - Returns `false` if `parent == child`, or if either handle does not exist in `store`, or if `child` is an ancestor of `parent` (preventing hierarchy cycles).
  - If `child` already has an `old_parent`, remove `child` from `old_parent.children`.
  - Set `child.parent = Some(parent)` and append `child` to `parent.children`. Return `true`.
- `translate_node(store, node, dx)` adds `dx` to `node.local_x` if `node` exists in `store` and returns `true`; otherwise returns `false`.
- `world_x(store, node)` returns `None` if `node` does not exist in `store`; otherwise sums `local_x` along the `parent` chain from `node` up to the root and returns `Some(total)`.

## Constraints
- **Use `Store<T>` and `Handle<T>`**.
- **Scope borrows cleanly**: Never hold two simultaneous mutable borrows into `store`.
- **No `unsafe`**.

## Faro API Contract
```faro
pub struct SceneNode {
    pub id: u64,
    pub local_x: i64,
    pub parent: Option<Handle<SceneNode>>,
    pub children: Vec<Handle<SceneNode>>,
}

pub fn spawn_entity(inout store: Store<SceneNode>, id: u64, local_x: i64) -> Handle<SceneNode> uses [Alloc]

pub fn attach_child(inout store: Store<SceneNode>, parent: Handle<SceneNode>, child: Handle<SceneNode>) -> bool uses [Alloc]

pub fn translate_node(inout store: Store<SceneNode>, node: Handle<SceneNode>, dx: i64) -> bool

pub fn world_x(store: Store<SceneNode>, node: Handle<SceneNode>) -> Option<i64>
```

## Rust API Contract
Uses `faro_rust_baseline::{Handle, Store}`:
```rust
use faro_rust_baseline::{Handle, Store};

#[derive(Debug, Clone)]
pub struct SceneNode {
    pub id: u64,
    pub local_x: i64,
    pub parent: Option<Handle<SceneNode>>,
    pub children: Vec<Handle<SceneNode>>,
}

pub fn spawn_entity(store: &mut Store<SceneNode>, id: u64, local_x: i64) -> Handle<SceneNode>

pub fn attach_child(store: &mut Store<SceneNode>, parent: Handle<SceneNode>, child: Handle<SceneNode>) -> bool

pub fn translate_node(store: &mut Store<SceneNode>, node: Handle<SceneNode>, dx: i64) -> bool

pub fn world_x(store: &Store<SceneNode>, node: Handle<SceneNode>) -> Option<i64>
```
