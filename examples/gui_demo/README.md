# Faro Reactive GUI Demo

An interactive reactive web/TUI GUI application written in 100% Faro using `std/ui`, `std/http`, and `std/net`.

## Features

- **Reactive signals**: `SignalI64` counter and `SignalStr` status with change-only version tracking (`signal_i64_update`, `signal_i64_set`, `signal_str_set`).
- **Declarative UI tree**: `UiTree` with `Heading`, `Card`, `HStack`, `VStack`, `Badge`, `Text`, and `Button` components rendered to HTML5 (`ui_render_html`) or terminal TUI (`ui_render_ansi`).
- **HTTP GUI server**: Listens on `127.0.0.1:8787` and handles `GET /`, `GET /health`, `POST /action/inc`, `POST /action/dec`, and `POST /action/reset`.

## Test & Run

```sh
# Run unit & HTTP dispatch tests (0 leaks verified)
faroc test examples/gui_demo

# Launch the GUI server on http://127.0.0.1:8787
faroc run examples/gui_demo
```
