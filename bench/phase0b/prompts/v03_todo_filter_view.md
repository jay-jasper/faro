# Problem v03: Filterable Todo List View

## Goal
Implement a reactive todo list view with `All` / `Active` / `Completed` filter modes, remaining-item counting, and per-item completion checkboxes.

## Behavior Requirements
- `FilterMode` has variants `All`, `Active`, and `Completed`.
- `TodoEntry` has `pub label: String` and `pub done: Signal<bool>`.
- `TodoViewState` has `pub filter: Signal<FilterMode>` and `pub entries: Vec<TodoEntry>`.
- `remaining_todos(state)` returns the count of entries in `state.entries` where `Ui.read(entry.done) == false`.
- `todo_filter_view(state)` returns a `ui.vstack` (`gap: 8`) containing:
  - A filter bar (`ui.hstack`, `gap: 8`) with buttons `"All"`, `"Active"`, and `"Completed"` that set `state.filter` to `FilterMode.All`, `FilterMode.Active`, and `FilterMode.Completed` respectively. (Capture the `Signal<FilterMode>` handle in each button closure.)
  - A `ui.text` displaying `"Remaining: {count}"` using `remaining_todos(state)`.
  - For each `entry` in `state.entries` matching the active filter (`All`: all entries; `Active`: `!done`; `Completed`: `done`), a `ui.hstack` (`gap: 8`) containing a `ui.checkbox` (whose `on_toggle` sets `entry.done`) and `ui.text(entry.label)`.

## Faro API Contract
```faro
pub enum FilterMode {
    All,
    Active,
    Completed,
}

pub struct TodoEntry {
    pub label: String,
    pub done: Signal<bool>,
}

pub struct TodoViewState {
    pub filter: Signal<FilterMode>,
    pub entries: Vec<TodoEntry>,
}

pub fn remaining_todos(state: TodoViewState) -> usize uses [Ui]

pub fn todo_filter_view(state: TodoViewState) -> View uses [Alloc, Ui]
```

## Rust / Zig Baseline Notes
- **Rust**: Pass `&Ui` and `&TodoViewState` to `remaining_todos` and `todo_filter_view`; capture `Copy` `Signal` handles (not `&TodoViewState`) inside `'static` UI callbacks.
- **Zig**: Pass `*Ui` and `*const TodoViewState` and capture `Signal` handles by value in callback closures/contexts.
