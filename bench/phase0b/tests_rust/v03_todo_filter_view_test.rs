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
fn test_remaining_todos_tracks_checkbox_updates() {
    let ui = Ui::new();
    let state = TodoViewState {
        filter: ui.signal(FilterMode::All),
        entries: vec![
            TodoEntry {
                label: "Parse".to_string(),
                done: ui.signal(false),
            },
            TodoEntry {
                label: "Check".to_string(),
                done: ui.signal(true),
            },
            TodoEntry {
                label: "Emit".to_string(),
                done: ui.signal(false),
            },
        ],
    };
    assert_eq!(remaining_todos(&ui, &state), 2);

    ui.set(state.entries[0].done, true);
    assert_eq!(remaining_todos(&ui, &state), 1);

    ui.update(state.entries[1].done, |d| !d);
    assert_eq!(remaining_todos(&ui, &state), 2);

    let view = todo_filter_view(&ui, &state);
    let mut texts = Vec::new();
    collect_texts(&view, &mut texts);
    assert_eq!(texts, vec!["Remaining: 2", "Parse", "Check", "Emit"]);
}

#[test]
fn test_todo_filter_view_callbacks_and_filtering() {
    let ui = Ui::new();
    let state = TodoViewState {
        filter: ui.signal(FilterMode::All),
        entries: vec![
            TodoEntry {
                label: "Alpha".to_string(),
                done: ui.signal(false),
            },
            TodoEntry {
                label: "Beta".to_string(),
                done: ui.signal(true),
            },
        ],
    };

    let mut v_all = todo_filter_view(&ui, &state);
    let mut texts = Vec::new();
    collect_texts(&v_all, &mut texts);
    assert_eq!(texts, vec!["Remaining: 1", "Alpha", "Beta"]);

    // Click "Active" filter button and verify only Alpha is shown.
    assert!(click_button(&mut v_all, "Active"));
    assert_eq!(ui.read(state.filter), FilterMode::Active);
    let mut v_active = todo_filter_view(&ui, &state);
    texts.clear();
    collect_texts(&v_active, &mut texts);
    assert_eq!(texts, vec!["Remaining: 1", "Alpha"]);

    // Toggle Alpha's checkbox to done via its callback.
    if let View::VStack { children, .. } = &mut v_active {
        assert_eq!(children.len(), 3);
        if let View::HStack {
            children: row_children,
            ..
        } = &mut children[2]
        {
            if let View::Checkbox {
                checked,
                on_toggle,
            } = &mut row_children[0]
            {
                assert!(!*checked);
                on_toggle(true);
            } else {
                panic!("expected item checkbox");
            }
        } else {
            panic!("expected row HStack");
        }
    } else {
        panic!("expected root VStack");
    }
    assert_eq!(remaining_todos(&ui, &state), 0);

    // Click "Completed" filter button and verify both Alpha and Beta are shown.
    assert!(click_button(&mut v_active, "Completed"));
    assert_eq!(ui.read(state.filter), FilterMode::Completed);
    let mut v_done = todo_filter_view(&ui, &state);
    texts.clear();
    collect_texts(&v_done, &mut texts);
    assert_eq!(texts, vec!["Remaining: 0", "Alpha", "Beta"]);

    // Click "All" to switch back.
    assert!(click_button(&mut v_done, "All"));
    assert_eq!(ui.read(state.filter), FilterMode::All);
}
