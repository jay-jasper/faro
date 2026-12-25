# Faro Standard Library (`std/`)

Modular, 100%-Faro standard library packages with explicit capability annotations (`uses []`, `uses [Alloc]`, `uses [Alloc, Fs]`, `uses [Clock]`, `uses [Alloc, Rand]`, `uses [Alloc, Net]`, `uses [Alloc, Io]`) and verified zero-leak C11 compilation.

## Package Catalog

| Package | Manifest Name | Capabilities | Key Exported APIs |
| --- | --- | --- | --- |
| [`std/core`](core/faro.toml) | `std_core` | `uses []` (bare-metal / `--freestanding` safe) | **Math**: `min_i64`, `max_i64`, `clamp_i64`, `abs_i64`, `signum_i64`, `gcd_i64`, `lcm_i64`, `pow_u64`, `is_power_of_two_u64`<br>**ASCII**: `is_ascii_digit`, `is_ascii_upper`, `is_ascii_lower`, `is_ascii_alpha`, `is_ascii_alnum`, `is_ascii_hex`, `is_ascii_whitespace`, `to_ascii_upper`, `to_ascii_lower`, `hex_digit_value`<br>**Methods of numbers**: `abs`, `min`, `max` of `i64` and `f64`, `min`, `max` of `usize`<br>**Search**: `is_sorted_i64`, `binary_search_i64`, `lower_bound_i64` |
| [`std/collections`](collections/faro.toml) | `std_collections` | `uses [Alloc]` (queries/pops are `uses []`) | **Deque**: `DequeI64`, `deque_new`, `deque_len`, `deque_is_empty`, `deque_push_back`, `deque_push_front`, `deque_pop_front`, `deque_pop_back`, `deque_peek_front`, `deque_peek_back`; for any type: `Deque<T>` with `new`, `push_back`, `push_front`, `pop_front`, `pop_back`, `get`, `to_vec`<br>**Methods of `Vec<T>`**: `first`, `last`, `map`, `filter`, `fold`, `any`, `all`, `find`, `position`, `contains`, `concat`, `reverse`, `insert`, `sorted`, `sorted_by`<br>**Ordered Map**: `OrderedEntry`, `OrderedMap`, `ordered_map_new`, `ordered_map_len`, `ordered_map_is_empty`, `ordered_map_set`, `ordered_map_get`, `ordered_map_contains`, `ordered_map_remove`, `ordered_map_keys`<br>**Set**: `Set<K>` with `new`, `insert`, `contains`, `remove`, `to_vec`, `union`, `intersection`; `StringSet`, `string_set_new`, `string_set_len`, `string_set_insert`, `string_set_contains`, `string_set_remove`, `string_set_union`, `string_set_intersection`<br>**Sort**: `sort_i64`, `sort_strings` |
| [`std/text`](text/faro.toml) | `std_text` | `uses [Alloc]` (predicates/search are `uses []`) | **Methods of text**: `find`, `split`, `lines`, `replace`, `repeat`, `to_upper`, `to_lower`, and `join` of `Vec<String>`<br>**String**: `str_starts_with`, `str_ends_with`, `str_index_of`, `str_contains`, `str_trim_ascii`, `str_split`, `str_join`, `str_replace`, `str_repeat`, `str_to_upper_ascii`, `str_to_lower_ascii`<br>**Encoding**: `hex_encode`, `hex_decode`, `base64_encode`, `base64_decode`<br>**JSON**: `JsonKind`, `JsonVal`, `JsonDoc`, `json_escape`, `json_parse`, `json_stringify` |
| [`std/path`](path/faro.toml) | `std_path` | `uses [Alloc]` (`path_is_abs` is `uses []`) | `path_is_abs`, `path_join`, `path_normalize`, `path_parent`, `path_file_name`, `path_extension`, `path_stem`, `path_with_extension` |
| [`std/cli`](cli/faro.toml) | `std_cli` | `uses [Alloc]` (`cli_has_flag`, `cli_positional_count` are `uses []`) | `CliOpt`, `CliArgs`, `cli_parse`, `cli_has_flag`, `cli_get_opt`, `cli_positional_count`, `cli_positional_at` |
| [`std/testing`](testing/faro.toml) | `std_testing` | `uses []`, `uses [Alloc]` | `assert_true`, `assert_false`, `assert_eq_i64`, `assert_ne_i64`, `assert_eq_u64`, `assert_eq_str`, `assert_ne_str`, `assert_str_contains`<br>**Property tests** (`uses [Alloc]`): `prop_check_i64`, `prop_check_i64_pair`, `prop_check_vec_i64`, `prop_check_str`, and `prop_find_*` to get the shrunk input |
| [`std/crypto`](crypto/faro.toml) | `std_crypto` | `uses [Alloc]`, `uses [Alloc, Rand]`, `uses []` (`ct_eq_str`) | **Hashing & MAC**: `sha256_bytes`, `sha256_hex`, `hmac_sha256_hex`<br>**Constant-Time & CSPRNG**: `ct_eq_str` (`uses []`), `random_hex` (`uses [Alloc, Rand]`)<br>**Encryption with a tag**: `chacha20_poly1305_seal`, `chacha20_poly1305_open`<br>**Signatures**: `ed25519_public`, `ed25519_sign`, `ed25519_verify`<br>**Key exchange**: `x25519_public`, `x25519`, `hkdf_sha256`<br>**Hashes and random bytes**: `sha512`, `sha512_hex`, `hmac_sha256`, `random_bytes` |
| [`std/time`](time/faro.toml) | `std_time` | `uses [Clock]`, `uses [Alloc]`, `uses []` | **Clocks**: `now_unix_ms`, `monotonic_ns`, `sleep_ms` (`uses [Clock]`), `elapsed_ms` (`uses []`)<br>**UTC & Formatting**: `UtcDateTime`, `unix_ms_to_utc` (`uses []`), `format_duration_ms`, `format_unix_ms_iso8601` (`uses [Alloc]`) |
| [`std/log`](log/faro.toml) | `std_log` | `uses []`, `uses [Alloc]`, `uses [Alloc, Io]` | **Levels**: `LogLevel`, `log_level_rank`, `log_should_emit` (`uses []`), `log_level_name` (`uses [Alloc]`)<br>**Structured Formatting & Sink**: `LogField`, `log_format_text`, `log_format_json` (`uses [Alloc]`), `log_emit` (`uses [Alloc, Io]`) |
| [`std/fs`](fs/faro.toml) | `std_fs` | `uses [Fs]`, `uses [Alloc, Fs]` | **Queries & Mutations**: `fs_exists`, `fs_is_dir`, `fs_write_text`, `fs_ensure_dir`, `fs_remove_file`, `fs_remove_dir` (`uses [Fs]`)<br>**Files & Trees**: `fs_read_text`, `fs_list_dir`, `fs_read_lines`, `fs_write_lines`, `fs_copy_file`, `fs_walk_files` (`uses [Alloc, Fs]`) |
| [`std/net`](net/faro.toml) | `std_net` | `uses [Net]`, `uses [Alloc, Net]`, `uses [Alloc]` | **TCP**: `tcp_listen_ephemeral`, `tcp_local_port`, `tcp_connect`, `tcp_accept`, `tcp_write_all`, `tcp_shutdown`, `tcp_close` (`uses [Net]`), `tcp_read_chunk` (`uses [Alloc, Net]`)<br>**Pool**: `ConnPool`, `conn_pool_new`, `conn_pool_take`, `conn_pool_give`, `conn_pool_close`<br>**HTTP/1.1**: `HttpHeader`, `HttpRequest`, `HttpResponse`, `http_status_reason`, `http_parse_request`, `http_format_response`, `http_parse_response`, `http_get_header` (`uses [Alloc]`) |
| [`std/sync`](sync/faro.toml) | `std_sync` | `uses [Alloc]`, `uses []` | **Atomics & Mutex**: `atomic_counter_new`, `atomic_load`, `atomic_store`, `atomic_inc`, `atomic_dec`, `atomic_add`, `atomic_cas`, `mutex_counter_new`, `mutex_get`, `mutex_set`, `mutex_add`<br>**Channels**: `chan_new`, `chan_send`, `chan_try_recv`, `chan_recv`, `chan_close`, `chan_len`, `chan_drain_all` |
| [`std/http`](http/faro.toml) | `std_http` | `uses [Alloc]`, `uses [Alloc, Net]` | **URL & Query**: `SplitUrl`, `url_encode`, `url_decode`, `split_path_and_query`, `parse_query_string` (`uses [Alloc]`)<br>**Router**: `RouteMatch`, `route_match` (`uses [Alloc]`)<br>**Client**: `http_format_get_request` (`uses [Alloc]`), `http_read_response`, `http_get` (`uses [Alloc, Net]`), `http_pool_get`, `http_pool_send` (`uses [Alloc, Async, Net]`)<br>**Server** (HTTP/1.1 and HTTP/2): `HttpServer`, `HttpLimits`, `HttpExchange`, `http_listen`, `http_serve`, `http_stop`, `http_body`, `http_next`, `http_put_header`, `http_reply`, `http_start`, `http_write` |
| [`std/csv`](csv/faro.toml) | `std_csv` | `uses [Alloc]` | **RFC 4180 CSV**: `CsvRow`, `csv_parse_line`, `csv_format_row`, `csv_parse_table`, `csv_format_table` |
| [`std/regex`](regex/faro.toml) | `std_regex` | `uses [Alloc]` | **NFA Regular Expressions**: `RegexMatch`, `regex_is_match`, `regex_find`, `regex_find_all` |
| [`std/toml`](toml/faro.toml) | `std_toml` | `uses [Alloc]`, `uses []` | **TOML Parser & Serializer**: `TomlKind`, `TomlEntry`, `TomlDoc`, `toml_parse`, `toml_get_str`, `toml_stringify` (`uses [Alloc]`), `toml_get_int`, `toml_get_bool` (`uses []`) |
| [`std/uuid`](uuid/faro.toml) | `std_uuid` | `uses [Alloc, Rand]`, `uses [Alloc]`, `uses []` | **RFC 4122 UUID v4**: `uuid_v4` (`uses [Alloc, Rand]`), `uuid_v4_from_bytes` (`uses [Alloc]`), `uuid_is_valid`, `uuid_is_v4` (`uses []`) |
| [`std/jwt`](jwt/faro.toml) | `std_jwt` | `uses [Alloc]` | **JWT (HS256) & Base64URL**: `JwtVerifyResult`, `base64url_encode_bytes`, `base64url_encode_str`, `base64url_decode_str`, `jwt_sign_hs256`, `jwt_verify_hs256` |
| [`std/kv`](kv/faro.toml) | `std_kv` | `uses [Alloc, Fs]`, `uses [Alloc]`, `uses []` | **Persistent WAL KV Store**: `KvStore`, `kv_open`, `kv_put`, `kv_get`, `kv_delete`, `kv_len`, `kv_compact` (SHA-256 checksums + crash recovery) |
| [`std/compress`](compress/faro.toml) | `std_compress` | `uses [Alloc]`, `uses []` | **Compression & Checksum**: `adler32` (RFC 1950), `compress_lz77`, `decompress_lz77` (binary-safe LZ77) |
| [`std/db`](db/faro.toml) | `std_db` | `uses [Alloc, Fs]`, `uses [Alloc]` | **Embedded Document DB**: `Db`, `DbRecord`, `db_open`, `db_put`, `db_get`, `db_delete`, `db_list_collection`, `db_find_containing`, `db_count`, `db_compact` |
| [`std/tls`](tls/faro.toml) | `std_tls` | `uses [Alloc, Process]`, `uses []` | **HTTPS & X.509 TLS**: `HttpsResponse`, `tls_is_https_url`, `https_get`, `https_post`, `tls_generate_self_signed_cert`, `tls_inspect_cert_subject` |
| [`std/ui`](ui/faro.toml) | `std_ui` | `uses [Alloc, Ui]` | **User interfaces**: `View` from `row`, `column`, `scroll`, `text`, `button`, `text_field`, `checkbox`; `Screen` finds what changed and lays it out for a `Backend`; `ui_render_html`, `ui_render_ansi` |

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
std_crypto = { path = "../std/crypto" }
std_time = { path = "../std/time" }
std_log = { path = "../std/log" }
std_fs = { path = "../std/fs" }
std_net = { path = "../std/net" }
std_sync = { path = "../std/sync" }
std_http = { path = "../std/http" }
std_csv = { path = "../std/csv" }
std_regex = { path = "../std/regex" }
std_toml = { path = "../std/toml" }
std_uuid = { path = "../std/uuid" }
std_jwt = { path = "../std/jwt" }
```

Then run `faroc check .`, `faroc test .`, or `faroc build -o my_app .` from your package directory (`faroc` resolves transitive path dependencies topologically). For bare-metal targets (`--freestanding`), depend only on `uses []` packages such as `std_core`. See [docs/std-api.md](../docs/std-api.md) for the full generated API reference.
