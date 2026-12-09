# Problem u03: Filterable Todo Panel

## Goal
Implement a reactive todo filter panel where `TodoPanelState` owns a `Vec<TodoItem>` and each item holds a `Signal<bool>`, with interactive filter buttons and per-item completion checkboxes.

## Behavior Requirements
- `TodoFilter` has three variants: `All`, `Active`, `Done`.
- `TodoItem` has `pub title: String` and `pub done: Signal<bool>`.
- `TodoPanelState` has `pub filter: Signal<TodoFilter>` and `pub items: Vec<TodoItem>`.
- `remaining_count(state)` counts how many items in `state.items` have their `done` signal equal to `false`.
- `todo_panel_view(state)` renders a `ui.vstack` containing:
  - A filter bar (`ui.hstack`) with three `ui.button` controls (`"All"`, `"Active"`, `"Done"`) that set `state.filter` to the respective `TodoFilter` variant.
  - A remaining counter `ui.text` showing the count from `remaining_count(state)`.
  - For each `item` in `state.items` matching the active filter (`All`: all items; `Active`: `!done`; `Done`: `done`), an `ui.hstack` containing a `ui.checkbox` (whose `on_toggle` updates that item's `done` signal) and `ui.text(item.title)`.

## Constraints
- **Use `Signal<T>`, `Ui`, and `ui.*`**.
- **Valid escaping closures**: Callbacks registered on UI controls must be self-contained and must not borrow or move non-Copy/owned composite state.
- **No `unsafe`**.

## Faro API Contract
```faro
pub enum TodoFilter {
    All,
    Active,
    Done,
}

pub struct TodoItem {
    pub title: String,
    pub done: Signal<bool>,
}

pub struct TodoPanelState {
    pub filter: Signal<TodoFilter>,
    pub items: Vec<TodoItem>,
}

pub fn remaining_count(state: TodoPanelState) -> usize uses [Ui]

pub fn todo_panel_view(state: TodoPanelState) -> View uses [Alloc, Ui]
```

## Rust API Contract
Uses `faro_rust_baseline::{ui, Signal, Ui, View}`:
```rust
use faro_rust_baseline::{ui, Signal, Ui, View};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TodoFilter {
    All,
    Active,
    Done,
}

#[derive(Debug, Clone)]
pub struct TodoItem {
    pub title: String,
    pub done: Signal<bool>,
}

#[derive(Debug, Clone)]
pub struct TodoPanelState {
    pub filter: Signal<TodoFilter>,
    pub items: Vec<TodoItem>,
}

pub fn remaining_count(ui: &Ui, state: &TodoPanelState) -> usize

pub fn todo_panel_view(ui: &Ui, state: &TodoPanelState) -> View
```
