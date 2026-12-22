# Faro for Zed (`zed-faro`)

Official Zed editor extension for the **Faro** programming language:
- Syntax highlighting (`highlights.scm`), auto-indentation (`indents.scm`), bracket matching (`brackets.scm`), and symbol outline (`outline.scm`) for `.faro` files.
- Real-time diagnostics powered by the pure-Faro `faroc lsp` language server.

## Quick Install (Local Dev Extension)

1. **Install `faroc`** (zero Rust required — pure ISO C11 bootstrap):
   ```bash
   make install PREFIX="$HOME/.local"
   ```
   Ensure `$HOME/.local/bin` is on your `PATH` (or configure the path explicitly in Zed `settings.json` below).

2. **Load into Zed**:
   - Open Zed and press `Cmd+Shift+P` (`Ctrl+Shift+P` on Linux).
   - Run **`zed: install dev extension`**.
   - Select this directory: `editors/zed-faro`.

3. **Optional `settings.json`** (only needed if `faroc` is not in `PATH` or `~/.local/bin/faroc`):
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
