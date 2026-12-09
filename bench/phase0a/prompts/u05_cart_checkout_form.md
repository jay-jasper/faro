# Problem u05: Reactive Cart Checkout Form

## Goal
Implement a reactive shopping cart checkout form that computes order totals dynamically from quantity, promo code, and shipping selection using explicit numeric conversions.

## Behavior Requirements
- `total_cents(state)` computes the order total in cents:
  - Let `qty = Ui.read(state.quantity)` (converted explicitly via `u64.from_u32(qty)` in Faro, `u64::from(qty)` in Rust).
  - `subtotal = state.item_price_cents * qty_u64`.
  - If `Ui.read(state.promo_code).as_str().eq("SAVE500")` (or `== "SAVE500"` in Rust) and `subtotal >= 500`, `discount = 500`, else `0`.
  - If `qty > 0 && Ui.read(state.express_shipping)`, `shipping = 1500`, else `0`.
  - Return `subtotal - discount + shipping`.
- `checkout_view(state)` returns a `ui.vstack` containing:
  - Quantity controls (`ui.hstack`) with `"-"` `ui.button` (decrements `quantity` down to `0` via `Ui.update`), quantity `ui.text`, and `"+"` `ui.button` (increments `quantity` via `Ui.update`).
  - Promo code `ui.input` updating `state.promo_code`.
  - Express shipping `ui.checkbox` updating `state.express_shipping`.
  - Total summary `ui.text` displaying `total_cents(state)`.
  - `"Checkout"` `ui.button` setting `state.checked_out` to `true` only when `Ui.read(state.quantity) > 0`.

## Constraints
- **Use `Signal<T>`, `Ui`, and `ui.*`**.
- **Explicit numeric conversions**: In Faro, convert `u32` to `u64` using `u64.from_u32(...)` (no implicit widening or `as`).
- **No `unsafe`**.

## Faro API Contract
```faro
pub struct CartState {
    pub item_price_cents: u64,
    pub quantity: Signal<u32>,
    pub express_shipping: Signal<bool>,
    pub promo_code: Signal<String>,
    pub checked_out: Signal<bool>,
}

pub fn total_cents(state: CartState) -> u64 uses [Ui]

pub fn checkout_view(state: CartState) -> View uses [Alloc, Ui]
```

## Rust API Contract
Uses `faro_rust_baseline::{ui, Signal, Ui, View}`:
```rust
use faro_rust_baseline::{ui, Signal, Ui, View};

#[derive(Debug, Clone, Copy)]
pub struct CartState {
    pub item_price_cents: u64,
    pub quantity: Signal<u32>,
    pub express_shipping: Signal<bool>,
    pub promo_code: Signal<String>,
    pub checked_out: Signal<bool>,
}

pub fn total_cents(ui: &Ui, state: CartState) -> u64

pub fn checkout_view(ui: &Ui, state: CartState) -> View
```
