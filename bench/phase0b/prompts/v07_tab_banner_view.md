# Problem v07: Tabbed Notification Banner View

## Goal
Implement a reactive tabbed view with an optional dismissible alert banner that appears when unread alerts are positive and not yet dismissed.

## Behavior Requirements
- `TabKind` has variants `Overview`, `Alerts`, and `Audit`.
- `BannerViewState` holds `pub active_tab: Signal<TabKind>`, `pub unread_alerts: Signal<u32>`, and `pub banner_dismissed: Signal<bool>`.
- `init_banner_state(unread)` initializes `active_tab` to `TabKind.Overview`, `unread_alerts` to `unread`, and `banner_dismissed` to `false`.
- `tab_banner_view(state)` returns a `ui.vstack` (`gap: 8`) containing:
  - A tab bar (`ui.hstack`, `gap: 8`) with buttons `"Overview"`, `"Alerts"`, and `"Audit"` that set `state.active_tab` to the corresponding `TabKind` variant.
  - Conditional alert banner: if `!Ui.read(state.banner_dismissed) && Ui.read(state.unread_alerts) > 0`, include a `ui.hstack` (`gap: 8`) containing `ui.text(String.fmt("Unread alerts: {}", [Ui.read(state.unread_alerts).to_string()]))` and a `"Dismiss"` `ui.button` that sets `state.banner_dismissed` to `true`.
  - A tab content `ui.text` displaying `"Tab: Overview"`, `"Tab: Alerts"`, or `"Tab: Audit"` matching `Ui.read(state.active_tab)`.

## Faro API Contract
```faro
pub enum TabKind {
    Overview,
    Alerts,
    Audit,
}

pub struct BannerViewState {
    pub active_tab: Signal<TabKind>,
    pub unread_alerts: Signal<u32>,
    pub banner_dismissed: Signal<bool>,
}

pub fn init_banner_state(unread: u32) -> BannerViewState uses [Alloc, Ui]

pub fn tab_banner_view(state: BannerViewState) -> View uses [Alloc, Ui]
```

## Rust / Zig Baseline Notes
- **Rust**: Pass `&Ui` and `BannerViewState` (`Copy` struct of `Signal` handles) with `#[derive(Debug, Clone, Copy, PartialEq, Eq)]` on `TabKind`.
- **Zig**: Pass `*Ui` and `BannerViewState` by value with `TabKind` enum.
