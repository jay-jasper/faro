# `tree-sitter-faro`

Native [Tree-sitter](https://tree-sitter.github.io/tree-sitter/) grammar and editor query files for the **Faro** programming language.

## Features

- Full native Faro syntax in `grammar.js`:
  - Comments (`//` line comments and nested `/* ... */` block comments)
  - Attributes (`@test`, `@export("...")`, `@section("...")`, `@repr(C)`, `@panic_handler`, `@verify`, `@packed`, `@align(...)`, `@interrupt`)
  - Declarations (`module`/`mod`, `import`, `use`, `pub`, `struct`/`unique struct`/`view struct`, `enum`, `impl`, `trait`, `cap`, `type`, `const`, `static`, `extern`, `comptime`, `fn` with `<T>`, `inout`/`take`/`mut`, `-> Ret ! Err`, `uses [...]`, `contract { require ...; ensure ...; invariant ...; decreases ...; onfail ...; }`)
  - Statements & expressions (`let [mut]`, `if`/`else`, `while` with `invariant`/`decreases`, `for` with `..`/`..=`, `loop`, `match`, `return`, `break`, `continue`, `fail`, `defer`, `with`, `unsafe`, `comptime`, `?`, `.await`, closures, struct literals)
- Native Tree-sitter queries in `queries/`:
  - `highlights.scm`
  - `indents.scm`
  - `folds.scm`
  - `brackets.scm`
  - `outline.scm`
  - `runnables.scm`

## Building & Testing

Install the Tree-sitter CLI (`npm install` or `cargo install tree-sitter-cli`), then run from `editors/tree-sitter-faro/`:

```bash
# Generate the C parser from grammar.js
tree-sitter generate

# Run corpus tests (if corpus/ tests are added)
tree-sitter test

# Build the WASM grammar artifact (for Zed / web-tree-sitter)
tree-sitter build --wasm
```

## Integrating with `zed-faro`

Once `tree-sitter-faro` is published to a Git repository (and tagged at a commit), update `editors/zed-faro/extension.toml` to declare the native grammar:

```toml
[grammars.faro]
repository = "https://github.com/jay-jasper/faro" # or dedicated tree-sitter-faro repo
rev = "<commit-sha>"
path = "editors/tree-sitter-faro" # omit if hosted at repo root
```

Then update `editors/zed-faro/languages/faro/config.toml`:

```toml
grammar = "faro"
```

And replace the query files in `editors/zed-faro/languages/faro/` with the native queries from `editors/tree-sitter-faro/queries/`.
