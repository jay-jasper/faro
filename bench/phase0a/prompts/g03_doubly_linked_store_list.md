# Problem g03: Doubly-Linked List in Store

## Goal
Implement a doubly-linked list backed by `Store<ListNode>` and `Handle<ListNode>`, supporting front insertion, O(1) node unlinking/removal, and traversal length.

## Behavior Requirements
- `push_front(store, head, value)` inserts a new `ListNode` with `value`, `prev: None`, and `next: head`. If `head` is `Some(h)` and `h` exists in `store`, updates `h.prev = Some(new_h)`. Returns `new_h`.
- `unlink(store, head, target)`:
  - If `target` is not in `store`, returns `head` unchanged.
  - Otherwise reads `target`'s `prev` and `next` handles, removes `target` from `store` (`store.remove(target)`), updates `prev.next = next` (if `prev` is `Some`) and `next.prev = prev` (if `next` is `Some`).
  - If `head == Some(target)`, returns `next` as the new head; otherwise returns `head`.
- `list_len(store, head)` walks `next` links starting at `head` (stopping if `None` or if a handle is no longer in `store`) and returns the number of reachable nodes.

## Constraints
- **Use `Store<T>` and `Handle<T>`**: Do not use reference-counted cells or raw pointers.
- **No `unsafe`**.

## Faro API Contract
```faro
pub struct ListNode {
    pub value: i64,
    pub prev: Option<Handle<ListNode>>,
    pub next: Option<Handle<ListNode>>,
}

pub fn push_front(inout store: Store<ListNode>, head: Option<Handle<ListNode>>, value: i64) -> Handle<ListNode> uses [Alloc]

pub fn unlink(inout store: Store<ListNode>, head: Option<Handle<ListNode>>, target: Handle<ListNode>) -> Option<Handle<ListNode>>

pub fn list_len(store: Store<ListNode>, head: Option<Handle<ListNode>>) -> usize
```

## Rust API Contract
Uses `faro_rust_baseline::{Handle, Store}`:
```rust
use faro_rust_baseline::{Handle, Store};

#[derive(Debug, Clone, Copy)]
pub struct ListNode {
    pub value: i64,
    pub prev: Option<Handle<ListNode>>,
    pub next: Option<Handle<ListNode>>,
}

pub fn push_front(store: &mut Store<ListNode>, head: Option<Handle<ListNode>>, value: i64) -> Handle<ListNode>

pub fn unlink(store: &mut Store<ListNode>, head: Option<Handle<ListNode>>, target: Handle<ListNode>) -> Option<Handle<ListNode>>

pub fn list_len(store: &Store<ListNode>, head: Option<Handle<ListNode>>) -> usize
```
