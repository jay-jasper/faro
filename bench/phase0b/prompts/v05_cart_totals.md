# Problem v05: Shopping Cart Line Items and Promo Totals

## Goal
Implement a reactive shopping cart view with per-line quantity adjustment buttons, coupon and express-shipping toggles, and live total calculation in cents.

## Behavior Requirements
- `CartLine` has `pub name: String`, `pub price_cents: u64`, and `pub qty: Signal<u32>`.
- `CartState` has `pub lines: Vec<CartLine>`, `pub express_shipping: Signal<bool>`, and `pub coupon_applied: Signal<bool>`.
- `compute_cart_total_cents(state) -> u64 uses [Ui]`:
  - Computes `subtotal` as the sum over all lines in `state.lines` of `line.price_cents * u64.from_u32(Ui.read(line.qty))`.
  - If `Ui.read(state.coupon_applied)` is `true`, applies a 10% discount via integer arithmetic: `discounted = (subtotal * 9) / 10`; otherwise `discounted = subtotal`.
  - If `Ui.read(state.express_shipping)` is `true` and `subtotal > 0`, adds `750` cents; otherwise adds `0`.
  - Returns the resulting total in cents.
- `cart_view(state) -> View uses [Alloc, Ui]` returns a `ui.vstack` (`gap: 8`) containing:
  - For each `line` in `state.lines`: a `ui.hstack` (`gap: 8`) with `ui.text` showing line name and quantity, a `"+"` `ui.button` that increments `line.qty` by `1`, and a `"-"` `ui.button` that decrements `line.qty` by `1` if `qty > 0` (saturating at `0`).
  - Two `ui.checkbox` controls for `state.coupon_applied` and `state.express_shipping`.
  - A summary `ui.text` displaying `"Total: {total} cents"` using `compute_cart_total_cents(state)`.

## Faro API Contract
```faro
pub struct CartLine {
    pub name: String,
    pub price_cents: u64,
    pub qty: Signal<u32>,
}

pub struct CartState {
    pub lines: Vec<CartLine>,
    pub express_shipping: Signal<bool>,
    pub coupon_applied: Signal<bool>,
}

pub fn compute_cart_total_cents(state: CartState) -> u64 uses [Ui]

pub fn cart_view(state: CartState) -> View uses [Alloc, Ui]
```

## Rust / Zig Baseline Notes
- **Rust**: Pass `&Ui` and `&CartState`; capture `line.qty` (`Signal<u32>`, `Copy`) rather than `&CartState` inside button closures.
- **Zig**: Pass `*Ui` and `*const CartState`, capturing `Signal(u32)` handles by value.
