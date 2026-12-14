# Problem v01: Reactive Step Counter Panel

## Goal
Implement a reactive step counter panel using `Signal<i32>`, `Ui`, and `ui.*` view constructors, supporting configurable step increments, decrements, and reset.

## Behavior Requirements
- `CounterState` holds `pub count: Signal<i32>` and `pub step: Signal<i32>`.
- `init_counter_state()` initializes `count` to `0` and `step` to `1`.
- `counter_panel_view(state)` returns a `ui.vstack` (`gap: 8`) containing:
  - A `ui.text` displaying `"Count: {count} (step {step})"` formatted with `String.fmt`.
  - A `ui.hstack` (`gap: 8`) with three `ui.button` controls:
    - `"+Step"`: reads current `state.step` (`let s = Ui.read(step_sig)`) and updates `state.count` by adding `s` (`Ui.update(count_sig, |c| c + s)`).
    - `"-Step"`: reads current `state.step` and updates `state.count` by subtracting `s` (`Ui.update(count_sig, |c| c - s)`).
    - `"Reset"`: sets `state.count` back to `0`.

## Faro API Contract
```faro
pub struct CounterState {
    pub count: Signal<i32>,
    pub step: Signal<i32>,
}

pub fn init_counter_state() -> CounterState uses [Alloc, Ui]

pub fn counter_panel_view(state: CounterState) -> View uses [Alloc, Ui]
```

## Rust / Zig Baseline Notes
- **Rust**: Use reactive `Signal<i32>` handles (`Copy`) with `Ui` passed explicitly (`init_counter_state(ui: &Ui)`, `counter_panel_view(ui: &Ui, state: CounterState)`), cloning/capturing signal handles in closures.
- **Zig**: Model `Signal(i32)` handles backed by a `Ui` state table and construct a `View` tree with tagged callbacks.
