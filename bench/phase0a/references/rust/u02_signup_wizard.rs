use crate::{ui, Signal, Ui, View};

#[derive(Debug, Clone, Copy)]
pub struct WizardState {
    pub step: Signal<u32>,
    pub username: Signal<String>,
    pub accepted_terms: Signal<bool>,
    pub completed: Signal<bool>,
}

pub fn init_wizard(ui: &Ui) -> WizardState {
    WizardState {
        step: ui.signal(0_u32),
        username: ui.signal(String::new()),
        accepted_terms: ui.signal(false),
        completed: ui.signal(false),
    }
}

pub fn can_advance(ui: &Ui, state: WizardState) -> bool {
    match ui.read(state.step) {
        0 => ui.read(state.username).len() >= 3,
        1 => ui.read(state.accepted_terms),
        _ => false,
    }
}

pub fn wizard_view(ui: &Ui, state: WizardState) -> View {
    let step = ui.read(state.step);
    let header = ui::text(format!("Step {step}"));

    if step == 0 {
        let ui_user = ui.clone();
        let ui_next = ui.clone();
        return ui::vstack(
            8,
            vec![
                header,
                ui::input(ui.read(state.username), move |v| {
                    ui_user.set(state.username, v);
                }),
                ui::button("Next", move || {
                    if can_advance(&ui_next, state) {
                        ui_next.set(state.step, 1);
                    }
                }),
            ],
        );
    }

    if step == 1 {
        let ui_terms = ui.clone();
        let ui_back = ui.clone();
        let ui_next = ui.clone();
        return ui::vstack(
            8,
            vec![
                header,
                ui::checkbox(ui.read(state.accepted_terms), move |b| {
                    ui_terms.set(state.accepted_terms, b);
                }),
                ui::button("Back", move || ui_back.set(state.step, 0)),
                ui::button("Next", move || {
                    if can_advance(&ui_next, state) {
                        ui_next.set(state.step, 2);
                    }
                }),
            ],
        );
    }

    let summary = format!("Summary: {}", ui.read(state.username));
    let ui_back = ui.clone();
    let ui_finish = ui.clone();
    ui::vstack(
        8,
        vec![
            header,
            ui::text(summary),
            ui::button("Back", move || ui_back.set(state.step, 1)),
            ui::button("Finish", move || ui_finish.set(state.completed, true)),
        ],
    )
}
