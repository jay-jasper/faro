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
pub struct CartLine {
    pub name: String,
    pub price_cents: u64,
    pub qty: Signal<u32>,
}

#[derive(Debug, Clone)]
pub struct CartState {
    pub lines: Vec<CartLine>,
    pub express_shipping: Signal<bool>,
    pub coupon_applied: Signal<bool>,
}

pub fn compute_cart_total_cents(ui: &Ui, state: &CartState) -> u64 {
    let mut subtotal: u64 = 0;
    for line in &state.lines {
        let qty = ui.read(line.qty);
        subtotal += line.price_cents * u64::from(qty);
    }
    let discounted = if ui.read(state.coupon_applied) {
        (subtotal * 9) / 10
    } else {
        subtotal
    };
    let shipping: u64 = if ui.read(state.express_shipping) && subtotal > 0 {
        750
    } else {
        0
    };
    discounted + shipping
}

pub fn cart_view(ui: &Ui, state: &CartState) -> View {
    let mut children = Vec::new();

    for line in &state.lines {
        let qty_sig = line.qty;
        let qty = ui.read(qty_sig);
        let label = format!("{}: {qty}", line.name);
        let ui_inc = ui.clone();
        let ui_dec = ui.clone();
        let row = ui::hstack(
            8,
            vec![
                ui::text(label),
                ui::button("+", move || ui_inc.update(qty_sig, |q| q + 1)),
                ui::button("-", move || ui_dec.update(qty_sig, |q| q.saturating_sub(1))),
            ],
        );
        children.push(row);
    }

    let coupon_sig = state.coupon_applied;
    let express_sig = state.express_shipping;
    let ui_coupon = ui.clone();
    let ui_express = ui.clone();
    children.push(ui::checkbox(ui.read(coupon_sig), move |b| {
        ui_coupon.set(coupon_sig, b);
    }));
    children.push(ui::checkbox(ui.read(express_sig), move |b| {
        ui_express.set(express_sig, b);
    }));

    let total = compute_cart_total_cents(ui, state);
    children.push(ui::text(format!("Total: {total} cents")));

    ui::vstack(8, children)
}
