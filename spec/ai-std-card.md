# Faro Phase 0a Minimal Std Reference Card

Built-in types, capabilities, and methods in Phase 0a (`spec/std/phase0a_prelude.faro`).

## Text
- `str` (view): `.len() -> usize, .is_empty() -> bool, .byte_at(i: usize) -> u8, .slice(start: usize, end: usize) -> str, .bytes() -> Slice<u8>, .starts_with(prefix: str) -> bool, .ends_with(suffix: str) -> bool, .trim() -> str, .eq(other: str) -> bool, .parse_u64() -> Option<u64>, .parse_i64() -> Option<i64>, .parse_f64() -> Option<f64>, .to_string() -> String uses [Alloc]`
- `String` (shared): `String.new() -> String uses [Alloc], .len() -> usize, .is_empty() -> bool, .as_str() -> str, String.fmt(tmpl: static str, args: Slice<String>) -> String uses [Alloc], String.concat(parts: Slice<str>) -> String uses [Alloc]`

## Slices & Views
- `Slice<T>`: `Slice.empty(), .len() -> usize, .is_empty() -> bool, .slice(start: usize, end: usize) -> Slice<T>`, `s[i]`

## Containers (`owned`)
- `Vec<T>`: `Vec.new() uses [Alloc], Vec.with_capacity(capacity) uses [Alloc], .len(), .is_empty(), .push(inout self, take v) uses [Alloc], .pop(inout self) -> Option<T>, .at(i) -> Ref<T>, .at_mut(inout self, i) -> MutRef<T>, .take_at(inout self, i) -> T, .swap(inout self, i, j), .clear(inout self), .as_slice() -> Slice<T>`, `v[i]`, `v[i] = x`
- `Map<K, V>`: `Map.new() uses [Alloc], .len(), .is_empty(), .contains(k) -> bool, .get(k) -> Option<Ref<V>>, .insert(inout self, take k, take v) -> bool uses [Alloc], .remove(inout self, k) -> bool, .keys() -> Vec<K> uses [Alloc], .values() -> Vec<V> uses [Alloc]`, `for (k, v) in m`

## Shared & Graph Store
- `Shared<T>`: `Shared.new(take v) uses [Alloc], .get() -> Ref<T>, Shared.update(take s, f: fn(inout T)) -> Shared<T> uses [Alloc]`
- `Store<T>` (`Handle<T>`): `Store.new() uses [Alloc], .len(), .is_empty(), .insert(inout self, take v) -> Handle<T> uses [Alloc], .get(h) -> Option<Ref<T>>, .get_mut(inout self, h) -> Option<MutRef<T>>, .contains(h) -> bool, .remove(inout self, h) -> Option<T>, .handles() -> Vec<Handle<T>> uses [Alloc]`

## UI Capability & Views (`Signal<T>`)
- `Ui`: `Ui.signal(initial: T) -> Signal<T> uses [Alloc], Ui.read(sig) -> T, Ui.try_read(sig) -> Option<T>, Ui.set(sig, v), Ui.update(sig, f: fn(T) -> T), Ui.dispose(sig)`
- `use std.ui` (all `uses [Alloc]`): `row(Vec<View>)`, `column(..)`, `stack(..)`, `spacer()`, `scroll(View)`, `text(str)`, `button(str, || ..)`, `text_field(value, |s| ..)`, `checkbox(str, bool, |on| ..)`, all `-> View`. Then `.key(k)`, `.gap(px)`, `.padding(px)`, `.grow(share)`, `.align(Align.Fill)`, `.enabled(b)`, `.style(TextStyle.Title)`, `.tone(Tone.Danger)`, `.label(str)`, `.on_submit(|| ..)`.

## Systems
- `Clock.now() -> u64`
- `Atomic<T>`: `Atomic.new(v), .load(Ordering), .store(v, Ordering), .fetch_add(delta, Ordering) -> T`
- `Hardware.map(addr: usize) -> Mmio<T>, Hardware.asm(instr: static str), Hardware.read_reg(name: static str) -> u64, Hardware.write_reg(name: static str, v: u64)` (all require `unsafe` + `uses [Hardware]`)
- `Volatile<T>`: `.read() -> T uses [Hardware], .write(v) uses [Hardware]`

## Async
- `task.scope<T>(fn(TaskScope) -> T uses [Async]) -> T uses [Async]`; `TaskScope`: `.spawn(fn() uses [Async]), .spawn_parallel(fn())`; tasks assign their results to variables around the scope
