# Faro VS Code Extension (`vscode-faro`)

Syntax highlighting and Language Server Protocol (`faro lsp`) integration for `.faro` files with zero external npm dependencies.

## Features

- **TextMate grammar** for Faro keywords, capabilities (`Alloc`, `Clock`, `Fs`, etc.), `@attributes`, contracts (`contract`, `require`, `ensure`, `onfail`, `invariant`, `decreases`), types, numbers, strings, and nested comments.
- **Language configuration** for `//` & `/* ... */` comments, bracket matching, and auto-closing pairs.
- **Zero-dependency LSP client** spawning `faro lsp` over stdio (`Content-Length` framing) with:
  - Live diagnostics (`textDocument/publishDiagnostics`)
  - Hover signatures, capability `uses [...]`, and contracts (`textDocument/hover`)
  - Go to definition (`textDocument/definition`)
  - Canonical document formatting via `faro_fmt` (`textDocument/formatting`)
  - Quick-fix code actions from Faro's verified patches (`textDocument/codeAction`)

## Prerequisites

Build and install the `faro` CLI binary so it is on your `PATH` (or point `faro.serverPath` to it):

```sh
cargo install --path crates/faro-cli
```

## Installation (Local / Development)

1. Symlink or copy `editors/vscode-faro` into your VS Code extensions directory:
   ```sh
   ln -s "$(pwd)/editors/vscode-faro" ~/.vscode/extensions/vscode-faro
   ```
   Or open `editors/vscode-faro` in VS Code and press `F5` to launch an Extension Development Host.
2. Open any `.faro` file.
3. Optional: set `"faro.serverPath"` in VS Code settings if `faro` is not in your `PATH`:
   ```json
   {
     "faro.serverPath": "/path/to/faro"
   }
   ```
