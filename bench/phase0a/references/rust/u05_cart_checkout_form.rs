use crate::{ui, Signal, Ui, View};

#[derive(Debug, Clone, Copy)]
pub struct CartState {
    pub item_price_cents: u64,
    pub quantity: Signal<u32>,
    pub express_shipping: Signal<bool>,
    pub promo_code: Signal<String>,
    pub checked_out: Signal<bool>,
}

pub fn total_cents(ui: &Ui, state: CartState) -> u64 {
    let qty = ui.read(state.quantity);
    let qty_u64 = u64::from(qty);
    let subtotal = state.item_price_cents * qty_u64;
    let discount = if ui.read(state.promo_code) == "SAVE500" && subtotal >= 500 {
        500
    } else {
        0
    };
    let shipping = if qty > 0 && ui.read(state.express_shipping) {
        1500
    } else {
        0
    };
    subtotal - discount + shipping
}

pub fn checkout_view(ui: &Ui, state: CartState) -> View {
    let qty = ui.read(state.quantity);
    let express = ui.read(state.express_shipping);
    let promo = ui.read(state.promo_code);
    let total = total_cents(ui, state);

    let ui_dec = ui.clone();
    let ui_inc = ui.clone();
    let qty_controls = ui::hstack(
        8,
        vec![
            ui::button("-", move || {
                ui_dec.update(state.quantity, |q| q.saturating_sub(1));
            }),
            ui::text(qty.to_string()),
            ui::button("+", move || {
                ui_inc.update(state.quantity, |q| q + 1);
            }),
        ],
    );

    let ui_promo = ui.clone();
    let ui_ship = ui.clone();
    let ui_checkout = ui.clone();

    ui::vstack(
        8,
        vec![
            qty_controls,
            ui::input(promo, move |v| ui_promo.set(state.promo_code, v)),
            ui::checkbox(express, move |b| ui_ship.set(state.express_shipping, b)),
            ui::text(format!("Total: {total} cents")),
            ui::button("Checkout", move || {
                if ui_checkout.read(state.quantity) > 0 {
                    ui_checkout.set(state.checked_out, true);
                }
            }),
        ],
    )
}
