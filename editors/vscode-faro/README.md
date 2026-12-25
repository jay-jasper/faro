# Faro VS Code Extension (`vscode-faro`)

Syntax highlighting and Language Server Protocol (`faroc lsp`) integration for `.faro` files with zero external npm dependencies.

## Features

- **TextMate grammar** for Faro keywords, capabilities (`Alloc`, `Clock`, `Fs`, etc.), `@attributes`, contracts (`contract`, `require`, `ensure`, `onfail`, `invariant`, `decreases`), types, numbers, strings, and nested comments.
- **Language configuration** for `//` & `/* ... */` comments, bracket matching, and auto-closing pairs.
- **Zero-dependency LSP client** spawning `faroc lsp` over stdio (`Content-Length` framing) with:
  - Live diagnostics (`textDocument/publishDiagnostics`)
  - Hover signatures, capability `uses [...]`, and contracts (`textDocument/hover`)
  - Go to definition (`textDocument/definition`)
  - Canonical document formatting (`textDocument/formatting`)
  - Quick-fix code actions (`textDocument/codeAction`)
  - References and rename, also of the methods of a trait
  - Help with the arguments of a call, symbols of all packages (`Cmd+T` / `Ctrl+T`), and colors by what a name is

## Prerequisites

Build and install the `faroc` CLI binary so it is on your `PATH` (or point `faro.serverPath` to it):

```sh
make install
```

## Installation (Local / Development)

1. Symlink or copy `editors/vscode-faro` into your VS Code extensions directory:
   ```sh
   ln -s "$(pwd)/editors/vscode-faro" ~/.vscode/extensions/vscode-faro
   ```
   Or open `editors/vscode-faro` in VS Code and press `F5` to launch an Extension Development Host.
2. Open any `.faro` file.
3. Optional: set `"faro.serverPath"` in VS Code settings if `faroc` is not in your `PATH`:
   ```json
   {
     "faro.serverPath": "/path/to/faroc"
   }
   ```
