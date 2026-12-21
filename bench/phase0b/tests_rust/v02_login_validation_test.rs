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
fn test_login_form_validation_rules_and_render() {
    let ui = Ui::new();
    let state = init_login_form(&ui);
    assert!(!is_login_form_valid(&ui, state));
    assert!(!ui.read(state.submitted));
    assert_eq!(status_text(&login_form_view(&ui, state)), "Incomplete");

    ui.set(state.username, "alice".to_string());
    ui.set(state.password, "1234567".to_string());
    ui.set(state.accept_terms, true);
    assert!(!is_login_form_valid(&ui, state));
    assert_eq!(status_text(&login_form_view(&ui, state)), "Incomplete");

    ui.set(state.password, "12345678".to_string());
    assert!(is_login_form_valid(&ui, state));
    assert_eq!(status_text(&login_form_view(&ui, state)), "Ready");

    ui.set(state.accept_terms, false);
    assert!(!is_login_form_valid(&ui, state));

    ui.set(state.accept_terms, true);
    assert!(is_login_form_valid(&ui, state));
    assert_eq!(status_text(&login_form_view(&ui, state)), "Ready");
}

#[test]
fn test_login_form_callbacks_enforce_validation_on_submit() {
    let ui = Ui::new();
    let state = init_login_form(&ui);

    let mut view = login_form_view(&ui, state);
    if let View::VStack {
        gap,
        mut children,
    } = view
    {
        assert_eq!(gap, 8);
        assert_eq!(children.len(), 5);

        // Submit while incomplete should keep submitted == false.
        if let View::Button {
            label,
            on_click,
        } = &mut children[3]
        {
            assert_eq!(label, "Submit");
            on_click();
        } else {
            panic!("expected Submit button");
        }
        assert!(!ui.read(state.submitted));

        if let View::Input { on_change, .. } = &mut children[0] {
            on_change("bob".to_string());
        } else {
            panic!("expected username input");
        }
        if let View::Input { on_change, .. } = &mut children[1] {
            on_change("strongpass".to_string());
        } else {
            panic!("expected password input");
        }
        if let View::Checkbox { on_toggle, .. } = &mut children[2] {
            on_toggle(true);
        } else {
            panic!("expected terms checkbox");
        }

        assert!(is_login_form_valid(&ui, state));
        assert_eq!(status_text(&login_form_view(&ui, state)), "Ready");

        if let View::Button { on_click, .. } = &mut children[3] {
            on_click();
        }
        assert!(ui.read(state.submitted));
    } else {
        panic!("expected root VStack");
    }

    view = login_form_view(&ui, state);
    assert_eq!(status_text(&view), "Submitted");
}
