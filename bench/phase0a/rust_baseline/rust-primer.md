# Rust Phase 0a Baseline Primer & API Reference

Use standard safe Rust (edition 2021, zero `unsafe`, zero external dependencies beyond `faro_rust_baseline`). Follow each problem's exact Rust API contract.

## 1. Zero-Allocation Parsers (Lifetimes & Borrowing)

For parser problems (`p01`–`p05`), all token/entry types must borrow directly from the input `&'a str`:
- **Never** allocate `String` or `Vec` inside parser functions or cursor methods.
- **Keep input lifetime `'a` distinct from `&mut self` borrow**:
  If a cursor stores `src: &'a str` and advances `pos: usize`, declare:
  ```rust
  pub struct Token<'a> {
      pub text: &'a str,
  }

  pub struct Lexer<'a> {
      src: &'a str,
      pos: usize,
  }

  impl<'a> Lexer<'a> {
      pub fn new(src: &'a str) -> Self {
          Self { src, pos: 0 }
      }

      pub fn next(&mut self) -> Option<Token<'a>> {
          let bytes = self.src.as_bytes();
          while self.pos < bytes.len() && bytes[self.pos] == b' ' {
              self.pos += 1;
          }
          if self.pos >= bytes.len() {
              return None;
          }
          let start = self.pos;
          while self.pos < bytes.len() && bytes[self.pos] != b' ' {
              self.pos += 1;
          }
          Some(Token {
              text: &self.src[start..self.pos],
          })
      }
  }
  ```
- Returning `Option<Token<'a>>` (not `Option<Token<'_>>` tied to `&mut self`) allows callers to hold multiple tokens across repeated `cursor.next()` calls:
  ```rust
  pub fn first_and_last<'a>(input: &'a str) -> (Option<Token<'a>>, Option<Token<'a>>) {
      let mut lx = Lexer::new(input);
      let first = lx.next();
      let mut last = first;
      while let Some(tok) = lx.next() {
          last = Some(tok);
      }
      (first, last)
  }
  ```
- **UTF-8 slicing safety**: When scanning ASCII delimiters (`b' '`, `b'='`, `b','`, `b':'`, `b'\n'`, `b'"'`, `b'['`, `b']'`, etc.) with `src.as_bytes()`, indices immediately before/after ASCII bytes are always valid UTF-8 boundaries, so `&self.src[start..end]` is safe and panic-free.
- **Error types**: Use `Result<T, E>` (e.g., `Result<Header<'a>, HeaderErr>`), `#[derive(Debug, Clone, Copy, PartialEq, Eq)]` on fieldless enums and small borrowed token structs.

## 2. Mutable Graphs (`faro_rust_baseline::{Handle, Store}`)

For graph problems (`g01`–`g05`), use `Store<T>` and `Handle<T>` instead of `Rc<RefCell<T>>` or raw pointers:
- `Handle<T>` implements `Clone`, `Copy`, `PartialEq`, `Eq`, `Hash`, `Debug` regardless of `T`.
- `Store<T>` methods:
  - `Store::new() -> Store<T>`
  - `store.len() -> usize`, `store.is_empty() -> bool`
  - `store.insert(value: T) -> Handle<T>`
  - `store.get(h: Handle<T>) -> Option<&T>`
  - `store.get_mut(h: Handle<T>) -> Option<&mut T>`
  - `store.contains(h: Handle<T>) -> bool`
  - `store.remove(h: Handle<T>) -> Option<T>`
  - `store.handles() -> Vec<Handle<T>>`
- **Borrow-checker discipline**: `store.get_mut(a)` borrows `store` mutably, so drop/finish one `get_mut` scope before calling `store.get(b)` or `store.get_mut(b)`:
  ```rust
  let old_parent = store.get(node)?.parent;
  if let Some(op) = old_parent {
      if let Some(op_node) = store.get_mut(op) {
          op_node.children.retain(|&c| c != node);
      }
  }
  if let Some(n) = store.get_mut(node) {
      n.parent = Some(new_parent);
  }
  ```

## 3. Reactive UI (`faro_rust_baseline::{ui, Signal, Ui, View}`)

For UI problems (`u01`–`u05`), use `Ui`, `Signal<T>`, `View`, and `ui::*`:
- `Signal<T>` implements `Clone`, `Copy`, `PartialEq`, `Eq`, `Hash`, `Debug` for any `T`.
- `Ui` wraps `Rc<RefCell<...>>` and implements `Clone`:
  - `Ui::new() -> Ui`
  - `ui.signal<T: 'static>(initial: T) -> Signal<T>`
  - `ui.read<T: Clone + 'static>(sig: Signal<T>) -> T`
  - `ui.try_read<T: Clone + 'static>(sig: Signal<T>) -> Option<T>`
  - `ui.set<T: 'static>(sig: Signal<T>, value: T)`
  - `ui.update<T: Clone + 'static>(sig: Signal<T>, f: impl FnOnce(T) -> T)`
  - `ui.dispose<T: 'static>(sig: Signal<T>)`
- `ui` view constructors:
  - `ui::text(content: impl Into<String>) -> View`
  - `ui::vstack(gap: u32, children: Vec<View>) -> View`
  - `ui::hstack(gap: u32, children: Vec<View>) -> View`
  - `ui::button(label: impl Into<String>, on_click: impl FnMut() + 'static) -> View`
  - `ui::input(value: impl Into<String>, on_change: impl FnMut(String) + 'static) -> View`
  - `ui::checkbox(checked: bool, on_toggle: impl FnMut(bool) + 'static) -> View`
- **Closures & `Ui`**: Event callbacks require `'static`, so clone `ui` before moving it into each closure:
  ```rust
  let ui_btn = ui.clone();
  ui::button("Increment", move || ui_btn.update(count, |v| v + 1))
  ```
- **Clean compilation**: Generated code must compile with zero warnings (`RUSTFLAGS="-D warnings"`) and zero `unsafe`.
