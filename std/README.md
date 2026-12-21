# Faro Standard Library (`std/`)

Modular, 100%-Faro standard library packages with explicit capability annotations (`uses []` vs `uses [Alloc]`) and verified zero-leak C11 compilation.

## Package Catalog

| Package | Manifest Name | Capabilities | Key Exported APIs |
| --- | --- | --- | --- |
| [`std/core`](core/faro.toml) | `std_core` | `uses []` (bare-metal / `--freestanding` safe) | **Math**: `min_i64`, `max_i64`, `clamp_i64`, `abs_i64`, `signum_i64`, `gcd_i64`, `lcm_i64`, `pow_u64`, `is_power_of_two_u64`<br>**ASCII**: `is_ascii_digit`, `is_ascii_upper`, `is_ascii_lower`, `is_ascii_alpha`, `is_ascii_alnum`, `is_ascii_hex`, `is_ascii_whitespace`, `to_ascii_upper`, `to_ascii_lower`, `hex_digit_value`<br>**Search**: `is_sorted_i64`, `binary_search_i64`, `lower_bound_i64` |
| [`std/collections`](collections/faro.toml) | `std_collections` | `uses [Alloc]` (queries/pops are `uses []`) | **Deque**: `DequeI64`, `deque_new`, `deque_len`, `deque_is_empty`, `deque_push_back`, `deque_push_front`, `deque_pop_front`, `deque_pop_back`, `deque_peek_front`, `deque_peek_back`<br>**Ordered Map**: `OrderedEntry`, `OrderedMap`, `ordered_map_new`, `ordered_map_len`, `ordered_map_is_empty`, `ordered_map_set`, `ordered_map_get`, `ordered_map_contains`, `ordered_map_remove`, `ordered_map_keys`<br>**Set**: `StringSet`, `string_set_new`, `string_set_len`, `string_set_insert`, `string_set_contains`, `string_set_remove`, `string_set_union`, `string_set_intersection`<br>**Sort**: `sort_i64`, `sort_strings` |
| [`std/text`](text/faro.toml) | `std_text` | `uses [Alloc]` (predicates/search are `uses []`) | **String**: `str_starts_with`, `str_ends_with`, `str_index_of`, `str_contains`, `str_trim_ascii`, `str_split`, `str_join`, `str_replace`, `str_repeat`, `str_to_upper_ascii`, `str_to_lower_ascii`<br>**Encoding**: `hex_encode`, `hex_decode`, `base64_encode`, `base64_decode`<br>**JSON**: `JsonKind`, `JsonVal`, `JsonDoc`, `json_escape`, `json_parse`, `json_stringify` |
| [`std/path`](path/faro.toml) | `std_path` | `uses [Alloc]` (`path_is_abs` is `uses []`) | `path_is_abs`, `path_join`, `path_normalize`, `path_parent`, `path_file_name`, `path_extension`, `path_stem`, `path_with_extension` |
| [`std/cli`](cli/faro.toml) | `std_cli` | `uses [Alloc]` (`cli_has_flag`, `cli_positional_count` are `uses []`) | `CliOpt`, `CliArgs`, `cli_parse`, `cli_has_flag`, `cli_get_opt`, `cli_positional_count`, `cli_positional_at` |
| [`std/testing`](testing/faro.toml) | `std_testing` | `uses []` | `assert_true`, `assert_false`, `assert_eq_i64`, `assert_ne_i64`, `assert_eq_u64`, `assert_eq_str`, `assert_ne_str`, `assert_str_contains` |

## Depending on `std/` Packages in `faro.toml`

Add local path entries under `[dependencies]` in your package's `faro.toml` (adjusting relative paths to point to the repo's `std/` directory):

```toml
[package]
name = "my_app"
version = "0.1.0"
kind = "bin"
contracts = "pub"

[dependencies]
std_core = { path = "../std/core" }
std_collections = { path = "../std/collections" }
std_text = { path = "../std/text" }
std_path = { path = "../std/path" }
std_cli = { path = "../std/cli" }
std_testing = { path = "../std/testing" }
```

Then run `faro check`, `faro test --backend=c11`, or `faro build` from your package directory (`faro-pkg` resolves transitive path dependencies topologically). For bare-metal targets (`--freestanding`), depend only on `uses []` packages such as `std_core`.
