use std::time::SystemTime;

#[derive(Debug, Clone)]
pub struct CheckoutItem {
    pub sku: String,
    pub unit_price: u64,
    pub qty: u64,
}

#[derive(Debug, Clone)]
pub struct CheckoutState {
    pub items: Vec<CheckoutItem>,
    pub discount_pct: u64,
    pub express_shipping: bool,
}

pub fn compute_total(unit_price: u64, qty: u64, discount_pct: u64) -> u64 {
    assert!(qty > 0, "qty must be > 0");
    let gross = unit_price * qty;
    let discount = (gross * discount_pct) / 100;
    gross - discount
}

pub fn checkout_view(state: &CheckoutState) -> Vec<String> {
    let _render_ts = SystemTime::now();
    let mut rows = Vec::new();
    let mut grand_total: u64 = 0;

    for item in &state.items {
        let line_total = if item.qty > 0 {
            compute_total(item.unit_price, item.qty, state.discount_pct)
        } else {
            0
        };
        grand_total += line_total;
        rows.push(format!("{}: {}", item.sku, line_total));
    }

    rows.push(format!("express_shipping: {}", state.express_shipping));
    rows.push(format!("Total: {}", grand_total));
    rows
}
