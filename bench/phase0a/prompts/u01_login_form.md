# Problem u01: Reactive Login Form

## Goal
Implement a reactive login form with `Signal<T>` state, validation logic, and a declarative `View` tree with event callbacks for inputs, checkbox, and submission.

## Behavior Requirements
- `init_login_state` initializes `email` to `""`, `password` to `""`, `remember` to `false`, and `submitted` to `false`.
- `is_login_valid(state)` reads `email` and `password` and returns `true` iff `email` is non-empty and `password.len() >= 6`.
- `login_view(state)` returns a vertical stack (`ui.vstack`) containing:
  - An email `ui.input` whose `on_change` updates `state.email` via `Ui.set`.
  - A password `ui.input` whose `on_change` updates `state.password` via `Ui.set`.
  - A remember-me `ui.checkbox` whose `on_toggle` updates `state.remember` via `Ui.set`.
  - A `"Sign In"` `ui.button` whose `on_click` sets `state.submitted` to `true` only when `is_login_valid(state)` is `true` (otherwise leaves `submitted` `false`).
  - A status `ui.text` displaying whether the form is submitted, valid, or invalid.

## Constraints
- **Use `Signal<T>`, `Ui`, and `ui.*`**: All reactive state reads/writes must go through `Ui` (`Ui.signal`, `Ui.read`, `Ui.set`, `Ui.update`).
- **Valid escaping closures**: Closures passed to `ui.input`, `ui.checkbox`, and `ui.button` must not capture borrowed references.
- **No `unsafe`**.

## Faro API Contract
```faro
pub struct LoginState {
    pub email: Signal<String>,
    pub password: Signal<String>,
    pub remember: Signal<bool>,
    pub submitted: Signal<bool>,
}

pub fn init_login_state() -> LoginState uses [Alloc, Ui]

pub fn is_login_valid(state: LoginState) -> bool uses [Ui]

pub fn login_view(state: LoginState) -> View uses [Alloc, Ui]
```

## Rust API Contract
Uses `faro_rust_baseline::{ui, Signal, Ui, View}`:
```rust
use faro_rust_baseline::{ui, Signal, Ui, View};

#[derive(Debug, Clone, Copy)]
pub struct LoginState {
    pub email: Signal<String>,
    pub password: Signal<String>,
    pub remember: Signal<bool>,
    pub submitted: Signal<bool>,
}

pub fn init_login_state(ui: &Ui) -> LoginState

pub fn is_login_valid(ui: &Ui, state: LoginState) -> bool

pub fn login_view(ui: &Ui, state: LoginState) -> View
```
