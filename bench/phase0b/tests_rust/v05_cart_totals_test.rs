use solution::*;

fn collect_texts(view: &View, out: &mut Vec<String>) {
    match view {
        View::Text { content } => out.push(content.clone()),
        View::VStack { children, .. } | View::HStack { children, .. } => {
            for child in children {
                collect_texts(child, out);
            }
        }
        _ => {}
    }
}

#[test]
fn test_cart_totals_coupon_discount_and_express_shipping() {
    let ui = Ui::new();
    let state = CartState {
        lines: vec![
            CartLine {
                name: "Widget".to_string(),
                price_cents: 1000,
                qty: ui.signal(2),
            },
            CartLine {
                name: "Cable".to_string(),
                price_cents: 500,
                qty: ui.signal(1),
            },
        ],
        express_shipping: ui.signal(false),
        coupon_applied: ui.signal(false),
    };

    assert_eq!(compute_cart_total_cents(&ui, &state), 2500);

    ui.set(state.coupon_applied, true);
    assert_eq!(compute_cart_total_cents(&ui, &state), 2250);

    ui.set(state.express_shipping, true);
    assert_eq!(compute_cart_total_cents(&ui, &state), 3000);

    let view = cart_view(&ui, &state);
    let mut texts = Vec::new();
    collect_texts(&view, &mut texts);
    assert_eq!(texts, vec!["Widget: 2", "Cable: 1", "Total: 3000 cents"]);
}

#[test]
fn test_cart_view_callbacks_saturate_zero_and_skip_shipping_when_empty() {
    let ui = Ui::new();
    let state = CartState {
        lines: vec![CartLine {
            name: "Widget".to_string(),
            price_cents: 1000,
            qty: ui.signal(1),
        }],
        express_shipping: ui.signal(true),
        coupon_applied: ui.signal(true),
    };
    assert_eq!(compute_cart_total_cents(&ui, &state), 1650);

    let mut view = cart_view(&ui, &state);
    if let View::VStack {
        gap,
        mut children,
    } = view
    {
        assert_eq!(gap, 8);
        assert_eq!(children.len(), 4);

        // Decrement Widget qty from 1 -> 0, then decrement again (saturates at 0).
        if let View::HStack {
            children: row_children,
            ..
        } = &mut children[0]
        {
            if let View::Button { label, on_click } = &mut row_children[2] {
                assert_eq!(label, "-");
                on_click();
                on_click();
            } else {
                panic!("expected '-' button");
            }
        } else {
            panic!("expected cart line HStack");
        }
        assert_eq!(ui.read(state.lines[0].qty), 0);
        assert_eq!(compute_cart_total_cents(&ui, &state), 0);

        // Increment Widget qty back to 2 and disable coupon + express shipping via checkboxes.
        if let View::HStack {
            children: row_children,
            ..
        } = &mut children[0]
        {
            if let View::Button { label, on_click } = &mut row_children[1] {
                assert_eq!(label, "+");
                on_click();
                on_click();
            } else {
                panic!("expected '+' button");
            }
        }
        if let View::Checkbox { on_toggle, .. } = &mut children[1] {
            on_toggle(false);
        }
        if let View::Checkbox { on_toggle, .. } = &mut children[2] {
            on_toggle(false);
        }
        assert_eq!(compute_cart_total_cents(&ui, &state), 2000);
    } else {
        panic!("expected root VStack");
    }

    view = cart_view(&ui, &state);
    let mut texts = Vec::new();
    collect_texts(&view, &mut texts);
    assert_eq!(texts, vec!["Widget: 2", "Total: 2000 cents"]);
}
