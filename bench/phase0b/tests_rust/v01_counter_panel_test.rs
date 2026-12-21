use solution::*;

fn find_texts(view: &View, out: &mut Vec<String>) {
    match view {
        View::Text { content } => out.push(content.clone()),
        View::VStack { children, .. } | View::HStack { children, .. } => {
            for child in children {
                find_texts(child, out);
            }
        }
        _ => {}
    }
}

fn click_button(view: &mut View, target: &str) -> bool {
    match view {
        View::Button { label, on_click } if label == target => {
            on_click();
            true
        }
        View::VStack { children, .. } | View::HStack { children, .. } => {
            for child in children {
                if click_button(child, target) {
                    return true;
                }
            }
            false
        }
        _ => false,
    }
}

#[test]
fn test_counter_state_init_and_signal_updates() {
    let ui = Ui::new();
    let state = init_counter_state(&ui);
    assert_eq!(ui.read(state.count), 0);
    assert_eq!(ui.read(state.step), 1);

    ui.set(state.step, 5);
    let s = ui.read(state.step);
    ui.update(state.count, |c| c + s);
    ui.update(state.count, |c| c + s);
    assert_eq!(ui.read(state.count), 10);

    ui.update(state.count, |c| c - s);
    assert_eq!(ui.read(state.count), 5);

    let view = counter_panel_view(&ui, state);
    let mut texts = Vec::new();
    find_texts(&view, &mut texts);
    assert_eq!(texts, vec!["Count: 5 (step 5)".to_string()]);

    ui.set(state.count, 0);
    assert_eq!(ui.read(state.count), 0);
}

#[test]
fn test_counter_panel_view_callbacks_and_negative_steps() {
    let ui = Ui::new();
    let state = init_counter_state(&ui);
    ui.set(state.step, 3);
    ui.set(state.count, -9);

    let mut v1 = counter_panel_view(&ui, state);
    match &v1 {
        View::VStack { gap, children } => {
            assert_eq!(*gap, 8);
            assert_eq!(children.len(), 2);
        }
        _ => panic!("expected root VStack"),
    }

    assert!(click_button(&mut v1, "+Step"));
    assert_eq!(ui.read(state.count), -6);

    ui.set(state.step, 4);
    assert!(click_button(&mut v1, "+Step"));
    assert_eq!(ui.read(state.count), -2);

    assert!(click_button(&mut v1, "-Step"));
    assert_eq!(ui.read(state.count), -6);

    assert!(click_button(&mut v1, "Reset"));
    assert_eq!(ui.read(state.count), 0);

    let v2 = counter_panel_view(&ui, state);
    let mut texts = Vec::new();
    find_texts(&v2, &mut texts);
    assert_eq!(texts, vec!["Count: 0 (step 4)".to_string()]);
}
