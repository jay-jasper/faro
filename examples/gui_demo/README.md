# Faro GUI Demo

A small program with [`std/ui`](../../std/ui): its state is in signals, and one function turns the state into a `View`.
Here an HTTP server shows that view as HTML, and a button sends a request that runs what the button does.

- `src/app.faro`: `gui_page` is the interface; `gui_handle_request` answers `GET /`, `GET /health` and `POST /action/<key>`.
- `tests/`: presses buttons with `View.press`, and sends requests without a network.

## Test & Run

```sh
faroc test examples/gui_demo
faroc run examples/gui_demo      # http://127.0.0.1:8787
```
