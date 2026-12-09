use crate::{ui, Signal, Ui, View};

#[derive(Debug, Clone, Copy)]
pub struct SettingsState {
    pub host: Signal<String>,
    pub port_text: Signal<String>,
    pub tls_enabled: Signal<bool>,
    pub saved: Signal<bool>,
}

pub fn is_port_valid(ui: &Ui, state: SettingsState) -> bool {
    matches!(
        ui.read(state.port_text).parse::<u64>(),
        Ok(port) if (1..=65535).contains(&port)
    )
}

pub fn reset_settings(ui: &Ui, state: SettingsState) {
    ui.set(state.host, "localhost".to_string());
    ui.set(state.port_text, "8080".to_string());
    ui.set(state.tls_enabled, false);
    ui.set(state.saved, false);
}

pub fn settings_view(ui: &Ui, state: SettingsState) -> View {
    let host_val = ui.read(state.host);
    let port_val = ui.read(state.port_text);
    let tls_val = ui.read(state.tls_enabled);
    let saved_val = ui.read(state.saved);
    let port_ok = is_port_valid(ui, state);

    let status = if !port_ok {
        "Invalid port"
    } else if saved_val {
        "Saved"
    } else {
        "Unsaved changes"
    };

    let ui_reset = ui.clone();
    let ui_save = ui.clone();
    let actions = ui::hstack(
        8,
        vec![
            ui::button("Reset", move || reset_settings(&ui_reset, state)),
            ui::button("Save", move || {
                if !ui_save.read(state.host).is_empty() && is_port_valid(&ui_save, state) {
                    ui_save.set(state.saved, true);
                }
            }),
        ],
    );

    let ui_host = ui.clone();
    let ui_port = ui.clone();
    let ui_tls = ui.clone();

    ui::vstack(
        8,
        vec![
            ui::input(host_val, move |v| {
                ui_host.set(state.host, v);
                ui_host.set(state.saved, false);
            }),
            ui::input(port_val, move |v| {
                ui_port.set(state.port_text, v);
                ui_port.set(state.saved, false);
            }),
            ui::checkbox(tls_val, move |b| {
                ui_tls.set(state.tls_enabled, b);
                ui_tls.set(state.saved, false);
            }),
            actions,
            ui::text(status),
        ],
    )
}
