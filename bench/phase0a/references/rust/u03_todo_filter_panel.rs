use crate::{ui, Signal, Ui, View};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TodoFilter {
    All,
    Active,
    Done,
}

#[derive(Debug, Clone)]
pub struct TodoItem {
    pub title: String,
    pub done: Signal<bool>,
}

#[derive(Debug, Clone)]
pub struct TodoPanelState {
    pub filter: Signal<TodoFilter>,
    pub items: Vec<TodoItem>,
}

pub fn remaining_count(ui: &Ui, state: &TodoPanelState) -> usize {
    state
        .items
        .iter()
        .filter(|item| !ui.read(item.done))
        .count()
}

pub fn todo_panel_view(ui: &Ui, state: &TodoPanelState) -> View {
    let filter_sig = state.filter;
    let ui_all = ui.clone();
    let ui_active = ui.clone();
    let ui_done = ui.clone();

    let filter_bar = ui::hstack(
        8,
        vec![
            ui::button("All", move || ui_all.set(filter_sig, TodoFilter::All)),
            ui::button("Active", move || {
                ui_active.set(filter_sig, TodoFilter::Active);
            }),
            ui::button("Done", move || ui_done.set(filter_sig, TodoFilter::Done)),
        ],
    );

    let rem = remaining_count(ui, state);
    let counter = ui::text(format!("Remaining: {rem}"));

    let mut children = vec![filter_bar, counter];
    let active_filter = ui.read(filter_sig);

    for item in &state.items {
        let is_done = ui.read(item.done);
        let show = match active_filter {
            TodoFilter::All => true,
            TodoFilter::Active => !is_done,
            TodoFilter::Done => is_done,
        };
        if show {
            let done_sig = item.done;
            let ui_toggle = ui.clone();
            let row = ui::hstack(
                8,
                vec![
                    ui::checkbox(is_done, move |b| ui_toggle.set(done_sig, b)),
                    ui::text(&item.title),
                ],
            );
            children.push(row);
        }
    }

    ui::vstack(8, children)
}
