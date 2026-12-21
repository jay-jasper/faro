use solution::*;

fn status_text(view: &View) -> String {
    match view {
        View::VStack { children, .. } => match children.last() {
            Some(View::Text { content }) => content.clone(),
            _ => panic!("expected status Text as last child"),
        },
        _ => panic!("expected root VStack"),
    }
}

#[test]
fn test_settings_dirty_tracking_on_name_and_alerts() {
    let ui = Ui::new();
    let state = init_settings(&ui, "prod".to_string(), true);
    assert!(!is_settings_dirty(&ui, &state));
    assert_eq!(status_text(&settings_view(&ui, &state)), "Clean");

    ui.set(state.draft_name, "staging".to_string());
    assert!(is_settings_dirty(&ui, &state));
    assert_eq!(status_text(&settings_view(&ui, &state)), "Modified");

    ui.set(state.draft_name, "prod".to_string());
    assert!(!is_settings_dirty(&ui, &state));

    ui.set(state.draft_alerts, false);
    assert!(is_settings_dirty(&ui, &state));
    assert_eq!(status_text(&settings_view(&ui, &state)), "Modified");
}

#[test]
fn test_settings_callbacks_and_reset_button() {
    let ui = Ui::new();
    let state = init_settings(&ui, "alpha".to_string(), false);

    let mut view = settings_view(&ui, &state);
    if let View::VStack {
        gap,
        mut children,
    } = view
    {
        assert_eq!(gap, 8);
        assert_eq!(children.len(), 4);

        if let View::Input { value, on_change } = &mut children[0] {
            assert_eq!(value, "alpha");
            on_change("beta".to_string());
        } else {
            panic!("expected Input");
        }
        if let View::Checkbox { checked, on_toggle } = &mut children[1] {
            assert!(!*checked);
            on_toggle(true);
        } else {
            panic!("expected Checkbox");
        }

        assert!(is_settings_dirty(&ui, &state));
        assert_eq!(status_text(&settings_view(&ui, &state)), "Modified");

        if let View::Button { label, on_click } = &mut children[2] {
            assert_eq!(label, "Reset");
            on_click();
        } else {
            panic!("expected Reset button");
        }
    } else {
        panic!("expected root VStack");
    }

    assert!(!is_settings_dirty(&ui, &state));
    assert_eq!(ui.read(state.draft_name), "alpha");
    assert!(!ui.read(state.draft_alerts));

    view = settings_view(&ui, &state);
    assert_eq!(status_text(&view), "Clean");
}
