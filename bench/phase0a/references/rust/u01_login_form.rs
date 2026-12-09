use crate::{ui, Signal, Ui, View};

#[derive(Debug, Clone, Copy)]
pub struct LoginState {
    pub email: Signal<String>,
    pub password: Signal<String>,
    pub remember: Signal<bool>,
    pub submitted: Signal<bool>,
}

pub fn init_login_state(ui: &Ui) -> LoginState {
    LoginState {
        email: ui.signal(String::new()),
        password: ui.signal(String::new()),
        remember: ui.signal(false),
        submitted: ui.signal(false),
    }
}

pub fn is_login_valid(ui: &Ui, state: LoginState) -> bool {
    !ui.read(state.email).is_empty() && ui.read(state.password).len() >= 6
}

pub fn login_view(ui: &Ui, state: LoginState) -> View {
    let email_val = ui.read(state.email);
    let pass_val = ui.read(state.password);
    let rem_val = ui.read(state.remember);
    let sub_val = ui.read(state.submitted);
    let valid = is_login_valid(ui, state);

    let status = if sub_val {
        "Submitted"
    } else if valid {
        "Valid"
    } else {
        "Invalid"
    };

    let ui_email = ui.clone();
    let ui_pass = ui.clone();
    let ui_rem = ui.clone();
    let ui_btn = ui.clone();

    ui::vstack(
        8,
        vec![
            ui::input(email_val, move |v| ui_email.set(state.email, v)),
            ui::input(pass_val, move |v| ui_pass.set(state.password, v)),
            ui::checkbox(rem_val, move |b| ui_rem.set(state.remember, b)),
            ui::button("Sign In", move || {
                if is_login_valid(&ui_btn, state) {
                    ui_btn.set(state.submitted, true);
                }
            }),
            ui::text(status),
        ],
    )
}
