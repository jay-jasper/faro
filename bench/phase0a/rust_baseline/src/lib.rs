#![forbid(unsafe_code)]

use std::any::Any;
use std::cell::RefCell;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::marker::PhantomData;
use std::rc::Rc;

/// A generational handle into a [`Store<T>`].
pub struct Handle<T> {
    index: usize,
    generation: u64,
    _marker: PhantomData<fn() -> T>,
}

impl<T> Clone for Handle<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Handle<T> {}

impl<T> PartialEq for Handle<T> {
    fn eq(&self, other: &Self) -> bool {
        self.index == other.index && self.generation == other.generation
    }
}

impl<T> Eq for Handle<T> {}

impl<T> Hash for Handle<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.index.hash(state);
        self.generation.hash(state);
    }
}

impl<T> fmt::Debug for Handle<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Handle")
            .field("index", &self.index)
            .field("generation", &self.generation)
            .finish()
    }
}

#[derive(Debug, Clone)]
enum Slot<T> {
    Occupied {
        generation: u64,
        value: T,
    },
    Vacant {
        generation: u64,
        next_free: Option<usize>,
    },
}

/// Generational arena store matching Faro's `Store<T>` API.
#[derive(Debug, Clone)]
pub struct Store<T> {
    slots: Vec<Slot<T>>,
    free_head: Option<usize>,
    len: usize,
}

impl<T> Default for Store<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> Store<T> {
    pub fn new() -> Self {
        Self {
            slots: Vec::new(),
            free_head: None,
            len: 0,
        }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn insert(&mut self, value: T) -> Handle<T> {
        self.len += 1;
        if let Some(index) = self.free_head {
            let (generation, next_free) = match &self.slots[index] {
                Slot::Vacant {
                    generation,
                    next_free,
                } => (*generation, *next_free),
                Slot::Occupied { .. } => unreachable!("free list pointed to occupied slot"),
            };
            self.free_head = next_free;
            self.slots[index] = Slot::Occupied { generation, value };
            Handle {
                index,
                generation,
                _marker: PhantomData,
            }
        } else {
            let index = self.slots.len();
            let generation = 1;
            self.slots.push(Slot::Occupied { generation, value });
            Handle {
                index,
                generation,
                _marker: PhantomData,
            }
        }
    }

    pub fn get(&self, h: Handle<T>) -> Option<&T> {
        match self.slots.get(h.index)? {
            Slot::Occupied { generation, value } if *generation == h.generation => Some(value),
            _ => None,
        }
    }

    pub fn get_mut(&mut self, h: Handle<T>) -> Option<&mut T> {
        match self.slots.get_mut(h.index)? {
            Slot::Occupied { generation, value } if *generation == h.generation => Some(value),
            _ => None,
        }
    }

    pub fn contains(&self, h: Handle<T>) -> bool {
        self.get(h).is_some()
    }

    pub fn remove(&mut self, h: Handle<T>) -> Option<T> {
        let slot = self.slots.get_mut(h.index)?;
        let current_gen = match slot {
            Slot::Occupied { generation, .. } if *generation == h.generation => *generation,
            _ => return None,
        };
        let next_gen = current_gen.wrapping_add(1);
        let old = std::mem::replace(
            slot,
            Slot::Vacant {
                generation: next_gen,
                next_free: self.free_head,
            },
        );
        self.free_head = Some(h.index);
        self.len -= 1;
        match old {
            Slot::Occupied { value, .. } => Some(value),
            Slot::Vacant { .. } => unreachable!(),
        }
    }

    pub fn handles(&self) -> Vec<Handle<T>> {
        let mut out = Vec::with_capacity(self.len);
        for (index, slot) in self.slots.iter().enumerate() {
            if let Slot::Occupied { generation, .. } = slot {
                out.push(Handle {
                    index,
                    generation: *generation,
                    _marker: PhantomData,
                });
            }
        }
        out
    }
}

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

/// Reactive UI state container matching Faro's `Ui` capability operations.
///
/// Clones share the underlying signal store via `Rc<RefCell<_>>` so event
/// callbacks can capture `ui.clone()` without lifetime parameters.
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

/// Minimal declarative UI tree matching Faro's Phase 0a `View` constructors.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_generational_lifecycle() {
        let mut store = Store::new();
        assert!(store.is_empty());
        let h1 = store.insert(10_u64);
        let h2 = store.insert(20_u64);
        assert_eq!(store.len(), 2);
        assert_eq!(store.get(h1), Some(&10));
        if let Some(v) = store.get_mut(h2) {
            *v = 25;
        }
        assert_eq!(store.remove(h1), Some(10));
        assert!(!store.contains(h1));
        assert_eq!(store.get(h1), None);
        let h3 = store.insert(30_u64);
        assert_ne!(h1, h3);
        assert_eq!(store.get(h1), None);
        assert_eq!(store.get(h3), Some(&30));
        assert_eq!(store.handles().len(), 2);
    }

    #[test]
    fn ui_signals_and_view_callbacks() {
        let ui = Ui::new();
        let count = ui.signal(0_i32);
        let ui_btn = ui.clone();
        let view = ui::vstack(
            8,
            vec![
                ui::text(format!("Count: {}", ui.read(count))),
                ui::button("Inc", move || ui_btn.update(count, |v| v + 1)),
            ],
        );
        if let View::VStack { mut children, .. } = view {
            if let Some(View::Button { mut on_click, .. }) = children.pop() {
                on_click();
            }
        }
        assert_eq!(ui.read(count), 1);
        ui.dispose(count);
        assert_eq!(ui.try_read(count), None);
    }
}
