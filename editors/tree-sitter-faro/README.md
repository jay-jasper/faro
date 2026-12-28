# `tree-sitter-faro`

Native [Tree-sitter](https://tree-sitter.github.io/tree-sitter/) grammar and editor query files for the **Faro** programming language.

- `grammar.js` follows `spec/grammar/faro.ebnf`. `src/scanner.c` finds the ends of lines that end a statement, and comments in comments.
- `queries/` has highlights, indents, folds, brackets, an outline and the Run buttons.

## Building & Testing

With the [Tree-sitter CLI](https://tree-sitter.github.io/tree-sitter/creating-parsers/1-getting-started.html) 0.25 installed:

```bash
# Makes src/parser.c, parses every .faro file of this repository, and checks the queries
python3 tools/grammar_test.py
```

It works in `build/tree-sitter-faro`, where `tree-sitter build --wasm` makes the file for web editors. CI runs the same test.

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
