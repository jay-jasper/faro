# Problem u02: Multi-Step Signup Wizard

## Goal
Implement a multi-step signup wizard (`step` 0, 1, 2) using reactive `Signal<T>` state, step-dependent validation, and conditional `View` rendering.

## Behavior Requirements
- `init_wizard` initializes `step` to `0`, `username` to `""`, `accepted_terms` to `false`, and `completed` to `false`.
- `can_advance(state)` reads `step`:
  - Step `0`: returns `true` iff `username.len() >= 3`.
  - Step `1`: returns `true` iff `accepted_terms` is `true`.
  - Any other step (`>= 2`): returns `false`.
- `wizard_view(state)` returns a `ui.vstack`:
  - Always shows a header `ui.text` indicating the current step (`String.fmt("Step {}", ...)`).
  - When `step == 0`: renders username `ui.input` and `"Next"` `ui.button` (advances `step` to `1` if `can_advance(state)`).
  - When `step == 1`: renders terms `ui.checkbox`, `"Back"` `ui.button` (sets `step` to `0`), and `"Next"` `ui.button` (advances `step` to `2` if `can_advance(state)`).
  - When `step >= 2`: renders summary `ui.text` with username, `"Back"` `ui.button` (sets `step` to `1`), and `"Finish"` `ui.button` (sets `completed` to `true`).

## Constraints
- **Use `Signal<T>`, `Ui`, and `ui.*`**.
- **Valid escaping closures**: No borrowed captures in event callbacks.
- **No `unsafe`**.

## Faro API Contract
```faro
pub struct WizardState {
    pub step: Signal<u32>,
    pub username: Signal<String>,
    pub accepted_terms: Signal<bool>,
    pub completed: Signal<bool>,
}

pub fn init_wizard() -> WizardState uses [Alloc, Ui]

pub fn can_advance(state: WizardState) -> bool uses [Ui]

pub fn wizard_view(state: WizardState) -> View uses [Alloc, Ui]
```

## Rust API Contract
Uses `faro_rust_baseline::{ui, Signal, Ui, View}`:
```rust
use faro_rust_baseline::{ui, Signal, Ui, View};

#[derive(Debug, Clone, Copy)]
pub struct WizardState {
    pub step: Signal<u32>,
    pub username: Signal<String>,
    pub accepted_terms: Signal<bool>,
    pub completed: Signal<bool>,
}

pub fn init_wizard(ui: &Ui) -> WizardState

pub fn can_advance(ui: &Ui, state: WizardState) -> bool

pub fn wizard_view(ui: &Ui, state: WizardState) -> View
```
