#![forbid(unsafe_code)]

use std::any::Any;
use std::cell::RefCell;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::marker::PhantomData;
use std::rc::Rc;

/// Copyable handle to a reactive UI signal in [`Ui`].
pub struct Signal<T> {
    id: usize,
    _marker: PhantomData<fn() -> T>,
}

impl<T> Clone for Signal<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Signal<T> {}

impl<T> PartialEq for Signal<T> {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl<T> Eq for Signal<T> {}

impl<T> Hash for Signal<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.id.hash(state);
    }
}

impl<T> fmt::Debug for Signal<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Signal").field("id", &self.id).finish()
    }
}

struct UiInner {
    slots: Vec<Option<Box<dyn Any>>>,
}

/// Reactive UI state container supporting signal allocation, reading, and updates.
#[derive(Clone)]
pub struct Ui {
    inner: Rc<RefCell<UiInner>>,
}

impl Default for Ui {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for Ui {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let count = self
            .inner
            .borrow()
            .slots
            .iter()
            .filter(|s| s.is_some())
            .count();
        f.debug_struct("Ui")
            .field("active_signals", &count)
            .finish()
    }
}

impl Ui {
    pub fn new() -> Self {
        Self {
            inner: Rc::new(RefCell::new(UiInner { slots: Vec::new() })),
        }
    }

    pub fn signal<T: 'static>(&self, initial: T) -> Signal<T> {
        let mut inner = self.inner.borrow_mut();
        let id = inner.slots.len();
        inner.slots.push(Some(Box::new(initial)));
        Signal {
            id,
            _marker: PhantomData,
        }
    }

    pub fn try_read<T: Clone + 'static>(&self, sig: Signal<T>) -> Option<T> {
        let inner = self.inner.borrow();
        let boxed = inner.slots.get(sig.id)?.as_ref()?;
        boxed.downcast_ref::<T>().cloned()
    }

    pub fn read<T: Clone + 'static>(&self, sig: Signal<T>) -> T {
        self.try_read(sig)
            .expect("attempted to read disposed or invalid Signal")
    }

    pub fn set<T: 'static>(&self, sig: Signal<T>, value: T) {
        let mut inner = self.inner.borrow_mut();
        if let Some(slot @ Some(_)) = inner.slots.get_mut(sig.id) {
            *slot = Some(Box::new(value));
        }
    }

    pub fn update<T: Clone + 'static>(&self, sig: Signal<T>, f: impl FnOnce(T) -> T) {
        let current = self.read(sig);
        let next = f(current);
        self.set(sig, next);
    }

    pub fn dispose<T: 'static>(&self, sig: Signal<T>) {
        let mut inner = self.inner.borrow_mut();
        if let Some(slot) = inner.slots.get_mut(sig.id) {
            *slot = None;
        }
    }
}

/// Minimal declarative UI tree.
pub enum View {
    Text {
        content: String,
    },
    VStack {
        gap: u32,
        children: Vec<View>,
    },
    HStack {
        gap: u32,
        children: Vec<View>,
    },
    Button {
        label: String,
        on_click: Box<dyn FnMut()>,
    },
    Input {
        value: String,
        on_change: Box<dyn FnMut(String)>,
    },
    Checkbox {
        checked: bool,
        on_toggle: Box<dyn FnMut(bool)>,
    },
}

pub mod ui {
    use super::View;

    pub fn text(content: impl Into<String>) -> View {
        View::Text {
            content: content.into(),
        }
    }

    pub fn vstack(gap: u32, children: Vec<View>) -> View {
        View::VStack { gap, children }
    }

    pub fn hstack(gap: u32, children: Vec<View>) -> View {
        View::HStack { gap, children }
    }

    pub fn button(label: impl Into<String>, on_click: impl FnMut() + 'static) -> View {
        View::Button {
            label: label.into(),
            on_click: Box::new(on_click),
        }
    }

    pub fn input(value: impl Into<String>, on_change: impl FnMut(String) + 'static) -> View {
        View::Input {
            value: value.into(),
            on_change: Box::new(on_change),
        }
    }

    pub fn checkbox(checked: bool, on_toggle: impl FnMut(bool) + 'static) -> View {
        View::Checkbox {
            checked,
            on_toggle: Box::new(on_toggle),
        }
    }
}

#[derive(Debug, Clone)]
pub struct SettingsState {
    pub saved_name: String,
    pub saved_alerts: bool,
    pub draft_name: Signal<String>,
    pub draft_alerts: Signal<bool>,
}

pub fn init_settings(ui: &Ui, name: String, alerts: bool) -> SettingsState {
    let draft_name = ui.signal(name.clone());
    let draft_alerts = ui.signal(alerts);
    SettingsState {
        saved_name: name,
        saved_alerts: alerts,
        draft_name,
        draft_alerts,
    }
}

pub fn is_settings_dirty(ui: &Ui, state: &SettingsState) -> bool {
    let name_dirty = ui.read(state.draft_name) != state.saved_name;
    let alerts_dirty = ui.read(state.draft_alerts) != state.saved_alerts;
    name_dirty || alerts_dirty
}

pub fn settings_view(ui: &Ui, state: &SettingsState) -> View {
    let draft_name_sig = state.draft_name;
    let draft_alerts_sig = state.draft_alerts;
    let saved_name = state.saved_name.clone();
    let saved_alerts = state.saved_alerts;

    let status = if is_settings_dirty(ui, state) {
        "Modified"
    } else {
        "Clean"
    };

    let ui_name = ui.clone();
    let ui_alerts = ui.clone();
    let ui_reset = ui.clone();

    ui::vstack(
        8,
        vec![
            ui::input(ui.read(draft_name_sig), move |v| {
                ui_name.set(draft_name_sig, v);
            }),
            ui::checkbox(ui.read(draft_alerts_sig), move |b| {
                ui_alerts.set(draft_alerts_sig, b);
            }),
            ui::button("Reset", move || {
                ui_reset.set(draft_name_sig, saved_name.clone());
                ui_reset.set(draft_alerts_sig, saved_alerts);
            }),
            ui::text(status),
        ],
    )
}
