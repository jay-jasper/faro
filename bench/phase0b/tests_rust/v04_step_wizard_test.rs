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
fn test_wizard_init_and_can_advance_per_step() {
    let ui = Ui::new();
    let state = init_wizard(&ui);
    assert_eq!(ui.read(state.step), 0);
    assert!(!ui.read(state.finished));
    assert!(!can_advance(&ui, state));

    let mut texts = Vec::new();
    collect_texts(&wizard_view(&ui, state), &mut texts);
    assert_eq!(texts, vec!["Step 0"]);

    ui.set(state.name, "Faro".to_string());
    assert!(can_advance(&ui, state));

    ui.set(state.step, 1);
    assert!(!can_advance(&ui, state));
    texts.clear();
    collect_texts(&wizard_view(&ui, state), &mut texts);
    assert_eq!(texts, vec!["Step 1"]);

    ui.set(state.agree, true);
    assert!(can_advance(&ui, state));

    ui.set(state.step, 2);
    assert!(can_advance(&ui, state));
    texts.clear();
    collect_texts(&wizard_view(&ui, state), &mut texts);
    assert_eq!(texts, vec!["Step 2", "Summary: Faro"]);
}

#[test]
fn test_wizard_flow_back_next_and_finish_callbacks() {
    let ui = Ui::new();
    let state = init_wizard(&ui);

    // Step 0: Next blocked when name is empty; Back at step 0 stays at 0.
    let mut v0 = wizard_view(&ui, state);
    assert!(click_button(&mut v0, "Back"));
    assert_eq!(ui.read(state.step), 0);
    assert!(click_button(&mut v0, "Next"));
    assert_eq!(ui.read(state.step), 0);

    // Enter name via Input callback and advance.
    if let View::VStack { children, .. } = &mut v0 {
        if let View::Input { on_change, .. } = &mut children[1] {
            on_change("User".to_string());
        } else {
            panic!("expected Input on step 0");
        }
    }
    assert!(click_button(&mut v0, "Next"));
    assert_eq!(ui.read(state.step), 1);

    // Step 1: Next blocked until agree checkbox is toggled.
    let mut v1 = wizard_view(&ui, state);
    assert!(click_button(&mut v1, "Next"));
    assert_eq!(ui.read(state.step), 1);

    if let View::VStack { children, .. } = &mut v1 {
        if let View::Checkbox { on_toggle, .. } = &mut children[1] {
            on_toggle(true);
        } else {
            panic!("expected Checkbox on step 1");
        }
    }
    assert!(click_button(&mut v1, "Next"));
    assert_eq!(ui.read(state.step), 2);

    // Step 2: Back goes to 1, Next returns to 2, Finish marks completed.
    let mut v2 = wizard_view(&ui, state);
    assert!(click_button(&mut v2, "Back"));
    assert_eq!(ui.read(state.step), 1);

    let mut v1_again = wizard_view(&ui, state);
    assert!(click_button(&mut v1_again, "Next"));
    assert_eq!(ui.read(state.step), 2);

    let mut v2_again = wizard_view(&ui, state);
    assert!(click_button(&mut v2_again, "Finish"));
    assert!(ui.read(state.finished));

    // Back is disabled once finished.
    let mut v_done = wizard_view(&ui, state);
    assert!(click_button(&mut v_done, "Back"));
    assert_eq!(ui.read(state.step), 2);

    let mut texts = Vec::new();
    collect_texts(&v_done, &mut texts);
    assert_eq!(texts, vec!["Completed", "Summary: User"]);
}
