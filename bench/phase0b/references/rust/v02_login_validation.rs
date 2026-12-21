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

#[derive(Debug, Clone, Copy)]
pub struct LoginFormState {
    pub username: Signal<String>,
    pub password: Signal<String>,
    pub accept_terms: Signal<bool>,
    pub submitted: Signal<bool>,
}

pub fn init_login_form(ui: &Ui) -> LoginFormState {
    LoginFormState {
        username: ui.signal(String::new()),
        password: ui.signal(String::new()),
        accept_terms: ui.signal(false),
        submitted: ui.signal(false),
    }
}

pub fn is_login_form_valid(ui: &Ui, state: LoginFormState) -> bool {
    let user_ok = !ui.read(state.username).is_empty();
    let pass_ok = ui.read(state.password).len() >= 8;
    let terms_ok = ui.read(state.accept_terms);
    user_ok && pass_ok && terms_ok
}

pub fn login_form_view(ui: &Ui, state: LoginFormState) -> View {
    let user_val = ui.read(state.username);
    let pass_val = ui.read(state.password);
    let terms_val = ui.read(state.accept_terms);
    let sub_val = ui.read(state.submitted);
    let valid = is_login_form_valid(ui, state);

    let status = if sub_val {
        "Submitted"
    } else if valid {
        "Ready"
    } else {
        "Incomplete"
    };

    let ui_user = ui.clone();
    let ui_pass = ui.clone();
    let ui_terms = ui.clone();
    let ui_btn = ui.clone();

    ui::vstack(
        8,
        vec![
            ui::input(user_val, move |v| ui_user.set(state.username, v)),
            ui::input(pass_val, move |v| ui_pass.set(state.password, v)),
            ui::checkbox(terms_val, move |b| ui_terms.set(state.accept_terms, b)),
            ui::button("Submit", move || {
                if is_login_form_valid(&ui_btn, state) {
                    ui_btn.set(state.submitted, true);
                }
            }),
            ui::text(status),
        ],
    )
}
