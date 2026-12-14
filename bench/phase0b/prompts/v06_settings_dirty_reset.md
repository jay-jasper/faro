# Problem v06: Settings Editor with Dirty Tracking and Reset

## Goal
Implement a reactive settings editor that tracks unsaved draft edits against saved defaults and provides a `"Reset"` button to revert draft signals back to saved values.

## Behavior Requirements
- `SettingsState` holds `pub saved_name: String`, `pub saved_alerts: bool`, `pub draft_name: Signal<String>`, and `pub draft_alerts: Signal<bool>`.
- `init_settings(name, alerts)` initializes `saved_name` to `name`, `saved_alerts` to `alerts`, `draft_name` to a signal initialized with `name`, and `draft_alerts` to a signal initialized with `alerts`.
- `is_settings_dirty(state) -> bool uses [Ui]`:
  - Returns `true` iff `!Ui.read(state.draft_name).as_str().eq(state.saved_name.as_str())` or `Ui.read(state.draft_alerts) != state.saved_alerts`.
- `settings_view(state) -> View uses [Alloc, Ui]` returns a `ui.vstack` (`gap: 8`) containing:
  - A `ui.input` initialized with `Ui.read(state.draft_name)` whose `on_change` sets `state.draft_name`.
  - A `ui.checkbox` initialized with `Ui.read(state.draft_alerts)` whose `on_toggle` sets `state.draft_alerts`.
  - A `"Reset"` `ui.button` whose `on_click` resets `state.draft_name` to `state.saved_name` and `state.draft_alerts` to `state.saved_alerts`.
  - A status `ui.text` displaying `"Modified"` when `is_settings_dirty(state)` is `true`, or `"Clean"` otherwise.

## Faro API Contract
```faro
pub struct SettingsState {
    pub saved_name: String,
    pub saved_alerts: bool,
    pub draft_name: Signal<String>,
    pub draft_alerts: Signal<bool>,
}

pub fn init_settings(name: String, alerts: bool) -> SettingsState uses [Alloc, Ui]

pub fn is_settings_dirty(state: SettingsState) -> bool uses [Ui]

pub fn settings_view(state: SettingsState) -> View uses [Alloc, Ui]
```

## Rust / Zig Baseline Notes
- **Rust**: Pass `&Ui` and `&SettingsState`; clone `saved_name: String` into the `"Reset"` `on_click` closure alongside the `Signal` handles.
- **Zig**: Pass `*Ui` and `*const SettingsState`, duplicating or slicing `saved_name` for the reset callback.
