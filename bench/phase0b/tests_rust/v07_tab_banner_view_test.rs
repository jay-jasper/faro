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
fn test_tab_banner_state_init_and_tab_switching() {
    let ui = Ui::new();
    let state = init_banner_state(&ui, 3);
    assert_eq!(ui.read(state.active_tab), TabKind::Overview);
    assert_eq!(ui.read(state.unread_alerts), 3);
    assert!(!ui.read(state.banner_dismissed));

    let mut texts = Vec::new();
    collect_texts(&tab_banner_view(&ui, state), &mut texts);
    assert_eq!(texts, vec!["Unread alerts: 3", "Tab: Overview"]);

    ui.set(state.active_tab, TabKind::Alerts);
    assert_eq!(ui.read(state.active_tab), TabKind::Alerts);
    texts.clear();
    collect_texts(&tab_banner_view(&ui, state), &mut texts);
    assert_eq!(texts, vec!["Unread alerts: 3", "Tab: Alerts"]);

    ui.set(state.active_tab, TabKind::Audit);
    assert_eq!(ui.read(state.active_tab), TabKind::Audit);
    texts.clear();
    collect_texts(&tab_banner_view(&ui, state), &mut texts);
    assert_eq!(texts, vec!["Unread alerts: 3", "Tab: Audit"]);
}

#[test]
fn test_tab_banner_callbacks_dismissal_and_zero_unread() {
    let ui = Ui::new();
    let zero_state = init_banner_state(&ui, 0);
    assert_eq!(ui.read(zero_state.unread_alerts), 0);
    let mut zero_texts = Vec::new();
    collect_texts(&tab_banner_view(&ui, zero_state), &mut zero_texts);
    assert_eq!(zero_texts, vec!["Tab: Overview"]);

    let active_state = init_banner_state(&ui, 4);
    let mut view = tab_banner_view(&ui, active_state);

    assert!(click_button(&mut view, "Alerts"));
    assert_eq!(ui.read(active_state.active_tab), TabKind::Alerts);

    assert!(click_button(&mut view, "Dismiss"));
    assert!(ui.read(active_state.banner_dismissed));

    let mut after_dismiss = tab_banner_view(&ui, active_state);
    let mut texts = Vec::new();
    collect_texts(&after_dismiss, &mut texts);
    assert_eq!(texts, vec!["Tab: Alerts"]);

    assert!(click_button(&mut after_dismiss, "Audit"));
    assert_eq!(ui.read(active_state.active_tab), TabKind::Audit);

    assert!(click_button(&mut after_dismiss, "Overview"));
    assert_eq!(ui.read(active_state.active_tab), TabKind::Overview);
}
