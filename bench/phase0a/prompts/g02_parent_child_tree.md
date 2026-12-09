# Problem g02: Mutable Parent-Child Tree

## Goal
Implement a mutable tree with bidirectional `parent` and `children` links in `Store<TreeNode>`, including cycle-safe reparenting.

## Behavior Requirements
- `create_root(store, value)` inserts a `TreeNode` with `parent: None` and empty `children`, returning its `Handle<TreeNode>`.
- `add_child(store, parent, value)` checks whether `parent` exists in `store`. If not, return `None`. Otherwise inserts a new `TreeNode` with `value`, `parent: Some(parent)`, and empty `children`, appends the new handle to `parent`'s `children`, and returns `Some(child_handle)`.
- `reparent(store, node, new_parent)`:
  - Returns `false` if `node == new_parent`, or if either `node` or `new_parent` does not exist in `store`.
  - Walks `parent` links starting from `new_parent` to verify `node` is NOT an ancestor of `new_parent` (preventing cycles); if `node` is found on that chain, return `false`.
  - If `node` currently has an `old_parent`, remove `node` from `old_parent.children`.
  - Set `node.parent = Some(new_parent)` and append `node` to `new_parent.children`. Return `true`.
- `depth_to_root(store, node)` returns `None` if `node` is not in `store`; otherwise walks `parent` links up to the root (`parent == None`) and returns `Some(depth)` (`0` for a root).

## Constraints
- **Use `Store<T>` and `Handle<T>`**.
- **Scope mutable borrows**: Perform sequential `store.get_mut(...)` updates so no two mutable references overlap.
- **No `unsafe`**.

## Faro API Contract
```faro
pub struct TreeNode {
    pub value: u64,
    pub parent: Option<Handle<TreeNode>>,
    pub children: Vec<Handle<TreeNode>>,
}

pub fn create_root(inout store: Store<TreeNode>, value: u64) -> Handle<TreeNode> uses [Alloc]

pub fn add_child(inout store: Store<TreeNode>, parent: Handle<TreeNode>, value: u64) -> Option<Handle<TreeNode>> uses [Alloc]

pub fn reparent(inout store: Store<TreeNode>, node: Handle<TreeNode>, new_parent: Handle<TreeNode>) -> bool uses [Alloc]

pub fn depth_to_root(store: Store<TreeNode>, node: Handle<TreeNode>) -> Option<usize>
```

## Rust API Contract
Uses `faro_rust_baseline::{Handle, Store}`:
```rust
use faro_rust_baseline::{Handle, Store};

#[derive(Debug, Clone)]
pub struct TreeNode {
    pub value: u64,
    pub parent: Option<Handle<TreeNode>>,
    pub children: Vec<Handle<TreeNode>>,
}

pub fn create_root(store: &mut Store<TreeNode>, value: u64) -> Handle<TreeNode>

pub fn add_child(store: &mut Store<TreeNode>, parent: Handle<TreeNode>, value: u64) -> Option<Handle<TreeNode>>

pub fn reparent(store: &mut Store<TreeNode>, node: Handle<TreeNode>, new_parent: Handle<TreeNode>) -> bool

pub fn depth_to_root(store: &Store<TreeNode>, node: Handle<TreeNode>) -> Option<usize>
```
