# To do

A window with [`std/ui`](../../std/ui): a field, a list with checkboxes, and buttons. The controls are those of the system.
It runs on macOS and, with GTK 4 (`libgtk-4-dev` on Debian and Ubuntu), on Linux. With `--target=ios` and `--target=android` it is an app; the [guide](../../docs/guide.md) says how.

- `src/todo.faro`: the state, and `todo_view`, which turns it into a `View`.
- `src/main.faro`: `ui_run` opens the window and comes back when it is closed.
- `tests/`: `ui_test` makes the same controls without showing them, and uses them like a person.

```sh
faroc run examples/todo
faroc test examples/todo
```
