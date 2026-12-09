# Problem u04: Validated Settings Editor

## Goal
Implement a reactive server settings editor with numeric port validation (`1..=65535`), reset-to-defaults action, and save gating.

## Behavior Requirements
- `is_port_valid(state)` reads `state.port_text`, parses it with `.as_str().parse_u64()` (or `.parse::<u64>()` in Rust), and returns `true` iff parsing succeeds with `1 <= port && port <= 65535`.
- `reset_settings(state)` resets `host` to `"localhost"`, `port_text` to `"8080"`, `tls_enabled` to `false`, and `saved` to `false`.
- `settings_view(state)` returns a `ui.vstack` containing:
  - Host `ui.input` bound to `state.host` (updates `host` and clears `saved` to `false` on change).
  - Port `ui.input` bound to `state.port_text` (updates `port_text` and clears `saved` to `false` on change).
  - TLS `ui.checkbox` bound to `state.tls_enabled` (updates `tls_enabled` and clears `saved` to `false` on toggle).
  - Action row (`ui.hstack`) with a `"Reset"` `ui.button` calling `reset_settings(state)` and a `"Save"` `ui.button` that sets `state.saved` to `true` only when `Ui.read(state.host).len() > 0 && is_port_valid(state)`.
  - Status `ui.text` reporting invalid port, saved state, or unsaved changes.

## Constraints
- **Use `Signal<T>`, `Ui`, and `ui.*`**.
- **No `unsafe`**.

## Faro API Contract
```faro
pub struct SettingsState {
    pub host: Signal<String>,
    pub port_text: Signal<String>,
    pub tls_enabled: Signal<bool>,
    pub saved: Signal<bool>,
}

pub fn is_port_valid(state: SettingsState) -> bool uses [Ui]

pub fn reset_settings(state: SettingsState) uses [Alloc, Ui]

pub fn settings_view(state: SettingsState) -> View uses [Alloc, Ui]
```

## Rust API Contract
Uses `faro_rust_baseline::{ui, Signal, Ui, View}`:
```rust
use faro_rust_baseline::{ui, Signal, Ui, View};

#[derive(Debug, Clone, Copy)]
pub struct SettingsState {
    pub host: Signal<String>,
    pub port_text: Signal<String>,
    pub tls_enabled: Signal<bool>,
    pub saved: Signal<bool>,
}

pub fn is_port_valid(ui: &Ui, state: SettingsState) -> bool

pub fn reset_settings(ui: &Ui, state: SettingsState)

pub fn settings_view(ui: &Ui, state: SettingsState) -> View
```
