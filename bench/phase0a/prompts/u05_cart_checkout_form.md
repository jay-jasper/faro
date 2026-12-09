# Problem u05: Reactive Cart Checkout Form

## Goal
Implement a reactive shopping cart checkout form that computes order totals dynamically from quantity, promo code, and shipping selection using explicit numeric conversions.

## Behavior Requirements
- `total_cents(state)` computes the order total in cents:
  - Read `state.quantity` (`qty: u32`) and widen it explicitly to `u64` (`qty_u64`).
  - `subtotal = state.item_price_cents * qty_u64`.
  - If `promo_code` equals `"SAVE500"` and `subtotal >= 500`, `discount = 500`, else `0`.
  - If `qty > 0` and `express_shipping` is `true`, `shipping = 1500`, else `0`.
  - Return `subtotal - discount + shipping`.
- `checkout_view(state)` returns a `ui.vstack` containing:
  - Quantity controls (`ui.hstack`) with `"-"` `ui.button` (decrements `quantity` down to `0`), quantity `ui.text`, and `"+"` `ui.button` (increments `quantity`).
  - Promo code `ui.input` updating `state.promo_code`.
  - Express shipping `ui.checkbox` updating `state.express_shipping`.
  - Total summary `ui.text` displaying `total_cents`.
  - `"Checkout"` `ui.button` setting `state.checked_out` to `true` only when `quantity > 0`.

## Constraints
- **Use `Signal<T>`, `Ui`, and `ui.*`**.
- **Explicit numeric conversions**: Widen `u32` to `u64` explicitly without implicit conversions or unsafe casts.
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
