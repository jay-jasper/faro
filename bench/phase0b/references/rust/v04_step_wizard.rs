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
pub struct WizardState {
    pub step: Signal<u32>,
    pub name: Signal<String>,
    pub agree: Signal<bool>,
    pub finished: Signal<bool>,
}

pub fn init_wizard(ui: &Ui) -> WizardState {
    WizardState {
        step: ui.signal(0_u32),
        name: ui.signal(String::new()),
        agree: ui.signal(false),
        finished: ui.signal(false),
    }
}

pub fn can_advance(ui: &Ui, state: WizardState) -> bool {
    let step = ui.read(state.step);
    if step == 0 {
        return !ui.read(state.name).is_empty();
    }
    if step == 1 {
        return ui.read(state.agree);
    }
    true
}

pub fn wizard_view(ui: &Ui, state: WizardState) -> View {
    let step = ui.read(state.step);
    let finished = ui.read(state.finished);

    let mut children = Vec::new();
    if finished {
        children.push(ui::text("Completed"));
    } else {
        children.push(ui::text(format!("Step {step}")));
    }

    if step == 0 {
        let ui_name = ui.clone();
        children.push(ui::input(ui.read(state.name), move |v| {
            ui_name.set(state.name, v);
        }));
    } else if step == 1 {
        let ui_agree = ui.clone();
        children.push(ui::checkbox(ui.read(state.agree), move |b| {
            ui_agree.set(state.agree, b);
        }));
    } else {
        children.push(ui::text(format!("Summary: {}", ui.read(state.name))));
    }

    let ui_back = ui.clone();
    let mut nav = vec![ui::button("Back", move || {
        let cur = ui_back.read(state.step);
        if cur > 0 && !ui_back.read(state.finished) {
            ui_back.set(state.step, cur - 1);
        }
    })];

    if step < 2 {
        let ui_next = ui.clone();
        nav.push(ui::button("Next", move || {
            if can_advance(&ui_next, state) {
                ui_next.update(state.step, |s| s + 1);
            }
        }));
    } else {
        let ui_finish = ui.clone();
        nav.push(ui::button("Finish", move || {
            ui_finish.set(state.finished, true);
        }));
    }
    children.push(ui::hstack(8, nav));

    ui::vstack(8, children)
}
