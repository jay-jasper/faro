# Problem v02: Reactive Login Form with Terms Validation

## Goal
Implement a reactive login form with `Signal<T>` state, password-length and terms-acceptance validation, and interactive inputs, checkbox, and submit button.

## Behavior Requirements
- `LoginFormState` holds `pub username: Signal<String>`, `pub password: Signal<String>`, `pub accept_terms: Signal<bool>`, and `pub submitted: Signal<bool>`.
- `init_login_form()` initializes `username` to `""`, `password` to `""`, `accept_terms` to `false`, and `submitted` to `false`.
- `is_login_form_valid(state)` returns `true` iff `!Ui.read(state.username).is_empty()`, `Ui.read(state.password).len() >= 8`, and `Ui.read(state.accept_terms) == true`.
- `login_form_view(state)` returns a `ui.vstack` (`gap: 8`) containing:
  - A username `ui.input` whose `on_change` updates `state.username`.
  - A password `ui.input` whose `on_change` updates `state.password`.
  - A terms `ui.checkbox` whose `on_toggle` updates `state.accept_terms`.
  - A `"Submit"` `ui.button` whose `on_click` sets `state.submitted` to `true` only when `is_login_form_valid(state)` is `true` (otherwise leaves `submitted` unchanged).
  - A status `ui.text` at the end displaying `"Submitted"` if `submitted` is `true`, `"Ready"` if valid, or `"Incomplete"` otherwise.

## Faro API Contract
```faro
pub struct LoginFormState {
    pub username: Signal<String>,
    pub password: Signal<String>,
    pub accept_terms: Signal<bool>,
    pub submitted: Signal<bool>,
}

pub fn init_login_form() -> LoginFormState uses [Alloc, Ui]

pub fn is_login_form_valid(state: LoginFormState) -> bool uses [Ui]

pub fn login_form_view(state: LoginFormState) -> View uses [Alloc, Ui]
```

## Rust / Zig Baseline Notes
- **Rust**: Pass `&Ui` explicitly to `init_login_form`, `is_login_form_valid`, and `login_form_view`; all `Signal<T>` fields are `Copy` handles.
- **Zig**: Pass `*Ui` explicitly and store `Signal(T)` IDs in `LoginFormState`.
