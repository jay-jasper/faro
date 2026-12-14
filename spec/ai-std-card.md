# Faro Phase 0a Minimal Std Reference Card

Built-in types, capabilities, and methods in Phase 0a (`spec/std/phase0a_prelude.faro`).

## Text
- `str` (view): `.len() -> usize, .is_empty() -> bool, .byte_at(i: usize) -> u8, .slice(start: usize, end: usize) -> str, .bytes() -> Slice<u8>, .starts_with(prefix: str) -> bool, .ends_with(suffix: str) -> bool, .trim() -> str, .eq(other: str) -> bool, .parse_u64() -> Option<u64>, .parse_i64() -> Option<i64>, .to_string() -> String uses [Alloc]`
- `String` (shared): `String.new() -> String uses [Alloc], .len() -> usize, .is_empty() -> bool, .as_str() -> str, String.fmt(tmpl: static str, args: Slice<String>) -> String uses [Alloc], String.concat(parts: Slice<str>) -> String uses [Alloc]`

## Slices & Views
- `Slice<T>`: `Slice.empty(), .len() -> usize, .is_empty() -> bool, .at(i: usize) -> Ref<T>, .slice(start: usize, end: usize) -> Slice<T>`
- `MutSlice<T>`: `.len() -> usize, .is_empty() -> bool, .at(i: usize) -> Ref<T>, .at_mut(inout self, i: usize) -> MutRef<T>, .swap(inout self, i: usize, j: usize), .as_slice() -> Slice<T>`

## Containers (`owned`)
- `Vec<T>`: `Vec.new() uses [Alloc], Vec.with_capacity(capacity) uses [Alloc], .len(), .is_empty(), .push(inout self, take v) uses [Alloc], .try_push(inout self, take v) -> () ! AllocErr uses [Alloc], .pop(inout self) -> Option<T>, .at(i) -> Ref<T>, .at_mut(inout self, i) -> MutRef<T>, .take_at(inout self, i) -> T, .swap(inout self, i, j), .clear(inout self), .as_slice() -> Slice<T>, .as_mut_slice(inout self) -> MutSlice<T>, .copy() -> Vec<T> uses [Alloc]`
- `Map<K, V>`: `Map.new() uses [Alloc], .len(), .is_empty(), .contains(k) -> bool, .get(k) -> Option<Ref<V>>, .insert(inout self, take k, take v) -> Option<V> uses [Alloc], .remove(inout self, k) -> Option<V>, .copy() -> Map<K, V> uses [Alloc]`

## Shared & Graph Store
- `Shared<T>`: `Shared.new(take v) uses [Alloc], Shared.try_new(take v) -> Shared<T> ! AllocErr uses [Alloc], .get() -> Ref<T>, Shared.update(take s, f: fn(inout T)) -> Shared<T> uses [Alloc]`
- `Store<T>` (`Handle<T>`): `Store.new() uses [Alloc], .len(), .is_empty(), .insert(inout self, take v) -> Handle<T> uses [Alloc], .get(h) -> Option<Ref<T>>, .get_mut(inout self, h) -> Option<MutRef<T>>, .contains(h) -> bool, .remove(inout self, h) -> Option<T>, .handles() -> Vec<Handle<T>> uses [Alloc]`

## UI Capability & Views (`Signal<T>`)
- `Ui`: `Ui.signal(initial: T) -> Signal<T> uses [Alloc], Ui.read(sig) -> T, Ui.try_read(sig) -> Option<T>, Ui.set(sig, v), Ui.update(sig, f: fn(T) -> T), Ui.dispose(sig)`
- `ui` (all `uses [Alloc]`): `ui.text(String) -> View, ui.vstack(gap: u32, take children: Vec<View>) -> View, ui.hstack(gap: u32, take children: Vec<View>) -> View, ui.button(label: String, take on_click: fn() uses [Ui]) -> View, ui.input(value: String, take on_change: fn(String) uses [Ui]) -> View, ui.checkbox(checked: bool, take on_toggle: fn(bool) uses [Ui]) -> View`

## Systems
- `Clock.now() -> u64`
- `Atomic<T>`: `Atomic.new(v), .load(Ordering), .store(v, Ordering), .fetch_add(delta, Ordering) -> T`
- `Hardware.map(addr: usize) -> Mmio<T>, Hardware.asm(instr: static str)` (both require `unsafe` + `uses [Hardware]`)
- `Volatile<T>`: `.read() -> T uses [Hardware], .write(v) uses [Hardware]`

## Async
- `task.scope<T>(fn(TaskScope) -> T uses [Async]) -> T uses [Async]`; `TaskScope`: `.spawn<T>(fn() -> T uses [Async]), .spawn_parallel<T>(fn() -> T)`
