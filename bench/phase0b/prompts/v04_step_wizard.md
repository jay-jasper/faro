# Problem v04: Multi-Step Onboarding Wizard

## Goal
Implement a 3-step onboarding wizard view (`step` `0`, `1`, `2`) with per-step validation, `"Back"` / `"Next"` / `"Finish"` controls, and completion status text.

## Behavior Requirements
- `WizardState` holds `pub step: Signal<u32>`, `pub name: Signal<String>`, `pub agree: Signal<bool>`, and `pub finished: Signal<bool>`.
- `init_wizard()` initializes `step` to `0`, `name` to `""`, `agree` to `false`, and `finished` to `false`.
- `can_advance(state) -> bool uses [Ui]`:
  - If `step == 0`: returns `!Ui.read(state.name).is_empty()`.
  - If `step == 1`: returns `Ui.read(state.agree)`.
  - Otherwise (`step >= 2`): returns `true`.
- `wizard_view(state) -> View uses [Alloc, Ui]` renders a `ui.vstack` (`gap: 8`):
  - If `Ui.read(state.finished)`: includes `ui.text("Completed")`.
  - Otherwise includes `ui.text(String.fmt("Step {}", [Ui.read(state.step).to_string()]))`.
  - On step `0`: includes a `ui.input` bound to `state.name`.
  - On step `1`: includes a `ui.checkbox` bound to `state.agree`.
  - On step `2`: includes a `ui.text` summary showing the entered name.
  - Navigation row (`ui.hstack`, `gap: 8`):
    - `"Back"` `ui.button`: if `step > 0` and not finished, decrements `state.step` by `1`.
    - `"Next"` `ui.button` (when `step < 2`): if `can_advance(state)` is `true`, increments `state.step` by `1`.
    - `"Finish"` `ui.button` (when `step >= 2`): sets `state.finished` to `true`.

## Faro API Contract
```faro
pub struct WizardState {
    pub step: Signal<u32>,
    pub name: Signal<String>,
    pub agree: Signal<bool>,
    pub finished: Signal<bool>,
}

pub fn init_wizard() -> WizardState uses [Alloc, Ui]

pub fn can_advance(state: WizardState) -> bool uses [Ui]

pub fn wizard_view(state: WizardState) -> View uses [Alloc, Ui]
```

## Rust / Zig Baseline Notes
- **Rust**: Pass `&Ui` explicitly and capture `WizardState` (all `Copy` `Signal` handles) inside `on_click` / `on_change` / `on_toggle` callbacks.
- **Zig**: Pass `*Ui` explicitly and store `Signal` handles in `WizardState`.
