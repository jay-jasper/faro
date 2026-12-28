# Faro for Zed (`zed-faro`)

Official Zed editor extension for the **Faro** programming language:
- Syntax highlighting (`highlights.scm`), auto-indentation (`indents.scm`), bracket matching (`brackets.scm`), symbol outline (`outline.scm`), and gutter Run/Test buttons (`runnables.scm`) for `.faro` files.
- Real-time multi-file diagnostics (`faro.toml`-aware), Hover signatures, Go-to-Definition (`Cmd+Click`), and Formatting (`Cmd+S`) powered by the pure-Faro `faroc lsp` language server.

## Quick Install (Local Dev Extension)

1. **Install `faroc`** (zero Rust required — pure ISO C11 bootstrap):
   ```bash
   make install PREFIX="$HOME/.local"
   ```
   After an update of the repository, run it again: an older `faroc` shows errors for syntax that it does not know. Then start the language server again (`Cmd+Shift+P`, **`editor: restart language server`**).

   `faroc run`, `faroc build`, and `faroc test` automatically discover `~/.local/share/faro/runtime` with zero flags.

2. **Load into Zed**:
   - Open Zed and press `Cmd+Shift+P` (`Ctrl+Shift+P` on Linux).
   - Run **`zed: install dev extension`**.
   - Select this directory: `editors/zed-faro`.

## Running & Testing `.faro` Programs in Zed

- **Gutter ▶ Play button**: Click the ▶ icon in the left gutter next to `fn main()` (runs `faroc run "$ZED_FILE"`) or `fn test_*()` (runs `faroc test` on the package).
- **Command Palette (`Cmd+Shift+P` → `task: spawn`)**: Run any task from `.zed/tasks.json`:
  - `Faro: Run Current File` (`faroc run "$ZED_FILE"`)
  - `Faro: Test Current Package` (`faroc test "$ZED_DIRNAME/.."`)
  - `Faro: Check Current File` (`faroc check "$ZED_FILE"`)
  - `Faro: Format Current File` (`faroc fmt "$ZED_FILE"`)
- **Terminal**:
  ```bash
  faroc run path/to/main.faro
  faroc test std/core
  ```

## Optional `settings.json`

Only needed if `faroc` is not in `PATH` or `~/.local/bin/faroc`:
```json
{
  "lsp": {
    "faroc-lsp": {
      "binary": {
        "path": "/path/to/faroc",
        "arguments": ["lsp"]
      }
    }
  }
}
```
