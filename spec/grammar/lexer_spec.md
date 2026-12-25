# Faro v0.2 Lexical Specification

This document defines the exact lexical rules shared by `tools/grammar_parse_smoke.py` (SP1) and `faro-syntax` (SP2 / Plan 2).

## 1. Comments & Whitespace

- Line comments: `//` to end of line (`///` doc comments are attached to trivia by `faro-syntax`, ignored as comments by the smoke lexer).
- Block comments: `/* ... */` (nested block comments supported).
- Horizontal whitespace: space (`0x20`), tab (`0x09`), carriage return (`0x0D`) are skipped.
- Newline (`0x0A`): triggers the Automatic Statement Termination rule (§4).

## 2. Reserved Keywords (41)

| Category | Keywords |
| :--- | :--- |
| Module & declarations (13) | `mod` `pub` `use` `fn` `struct` `enum` `trait` `impl` `type` `const` `static` `extern` `cap` |
| Bindings, ownership & value form (8) | `let` `mut` `self` `inout` `take` `unique` `view` `unsafe` |
| Control flow & concurrency (11) | `if` `else` `match` `for` `in` `while` `return` `break` `continue` `fail` `await` |
| Capabilities, contracts & comptime (9) | `uses` `with` `contract` `require` `ensure` `onfail` `invariant` `decreases` `comptime` |

## 3. Literals, Identifiers & Operators

- Boolean literals: `true`, `false` (distinct terminals `'true'`, `'false'`, not counted in the 41 keywords).
- `IDENT`: `[A-Za-z_][A-Za-z0-9_]*` excluding the 41 keywords and `true`/`false`.
- `INT_LIT`: `0x[0-9a-fA-F_]+` | `0b[01_]+` | `0o[0-7_]+` | `[0-9][0-9_]*`.
- `FLOAT_LIT`: `[0-9][0-9_]*\.[0-9][0-9_]*([eE][+-]?[0-9_]+)?` (must NOT consume `0..10` as a float: a `.` followed by `.` is tokenized as `INT_LIT` + `..`).
- `STRING_LIT`: `"([^"\\\n]|\\.)*"`, multiline `"""..."""`, raw `r"..."` / `r#"..."#` / `r"""..."""`, and interpolated `f"..."` / `f"""..."""` (where `{expr}` interpolates `expr.to_string()`, and `{{`/`}}` escape literal braces).
- `CHAR_LIT`: `'([^'\\\n]|\\.)'`.
- Multi-char punctuation/operators (maximal munch): `->`, `=>`, `..`, `||`, `&&`, `==`, `!=`, `<=`, `>=`, `<<`, `>>`.
- Single-char punctuation/operators: `(`, `)`, `{`, `}`, `[`, `]`, `,`, `:`, `;` (`SEMI`), `.`, `@`, `?`, `=`, `+`, `-`, `*`, `/`, `%`, `!`, `&`, `|`, `^`, `<`, `>`.

## 4. Automatic Statement Termination (Delimiter-Stack `SEMI` Rule)

Explicit `;` always emits `SEMI`.

The lexer maintains a delimiter stack `delim_stack`:
- Push `'('` on `(`, `'['` on `[`, `'{'` on `{`.
- Pop on matching `)`, `]`, `}`.

When a newline (`\n`) is encountered:
1. It is eligible to insert a virtual `SEMI` **only if**:
   - `delim_stack` is empty OR `delim_stack[-1] == '{'`; AND
   - the previous emitted token is in `STMT_END_TOKENS`:
     `{ IDENT, INT_LIT, FLOAT_LIT, STRING_LIT, CHAR_LIT, 'true', 'false', 'self', ')', ']', '}', '?', 'break', 'continue', 'return', 'await', '>' }`.
2. Look ahead past any whitespace, comments, and further newlines to the next real token `next_tok`.
   - Suppress virtual `SEMI` if `next_tok` is in `CONTINUATION_TOKENS`:
     `{ 'else', 'contract', 'uses', 'invariant', 'decreases', '{', '.' }`.
   - Suppress virtual `SEMI` if `next_tok` is `EOF` or `SEMI`.
3. Otherwise emit a single `SEMI` token (coalescing consecutive blank lines into at most one virtual `SEMI`).

## 5. Nested Generic Angle-Bracket Splitting (`>>`)

The lexer greedily tokenizes `>>` as `'>>'`. In type-argument positions where the LL(1) parser expects `'>'` (or an ε-reduction whose `FOLLOW` contains `'>'` and not `'>>'`), the parser splits `'>>'` into two `'>'` tokens so nested generics such as `Option<Ref<V>>` and `Vec<Handle<T>>` parse cleanly while `a >> 2` remains a single right-shift operator.
