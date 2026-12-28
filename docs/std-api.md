# Faro Standard Library API Reference

## std/cli

### Structs

#### `pub struct CliOpt`

- `key: String`
- `val: String`

#### `pub struct CliArgs`

- `flags: Vec<String>`
- `opts: Vec<CliOpt>`
- `positionals: Vec<String>`

### Functions

#### `pub fn cli_parse(argv: Vec<String>, value_flags: Vec<String>) -> CliArgs`

- Effects: `uses [Alloc]`

#### `pub fn cli_has_flag(args: CliArgs, name: str) -> bool`

- Effects: `pure`

#### `pub fn cli_get_opt(args: CliArgs, key: str) -> Option<String>`

- Effects: `uses [Alloc]`

#### `pub fn cli_positional_count(args: CliArgs) -> i64`

- Effects: `pure`

#### `pub fn cli_positional_at(args: CliArgs, idx: i64) -> Option<String>`

- Effects: `uses [Alloc]`

## std/collections

### Structs

#### `pub struct DequeI64`

- `buf: Vec<i64>`
- `head: usize`
- `len: usize`

#### `pub struct Deque<T>`

#### `pub struct Set<K>`

Each value once. The keys of a `Map` can be in it: numbers, `bool`, `char` and text.

#### `pub struct OrderedEntry`

- `key: String`
- `val: String`

#### `pub struct OrderedMap`

- `entries: Vec<OrderedEntry>`

#### `pub struct StringSet`

- `items: Vec<String>`

### Functions

#### `pub fn deque_new() -> DequeI64`

- Effects: `uses [Alloc]`

#### `pub fn deque_len(d: DequeI64) -> usize`

- Effects: `pure`

#### `pub fn deque_is_empty(d: DequeI64) -> bool`

- Effects: `pure`

#### `pub fn deque_push_back(inout d: DequeI64, val: i64)`

- Effects: `uses [Alloc]`

#### `pub fn deque_push_front(inout d: DequeI64, val: i64)`

- Effects: `uses [Alloc]`

#### `pub fn deque_pop_front(inout d: DequeI64) -> Option<i64>`

- Effects: `pure`

#### `pub fn deque_pop_back(inout d: DequeI64) -> Option<i64>`

- Effects: `pure`

#### `pub fn deque_peek_front(d: DequeI64) -> Option<i64>`

- Effects: `pure`

#### `pub fn deque_peek_back(d: DequeI64) -> Option<i64>`

- Effects: `pure`

#### `pub fn vec_map_i64(xs: Vec<i64>, f: fn(i64) -> i64) -> Vec<i64>`

- Effects: `uses [Alloc]`

#### `pub fn vec_filter_i64(xs: Vec<i64>, pred: fn(i64) -> bool) -> Vec<i64>`

- Effects: `uses [Alloc]`

#### `pub fn vec_fold_i64(xs: Vec<i64>, init: i64, f: fn(i64, i64) -> i64) -> i64`

- Effects: `pure`

#### `pub fn vec_any_i64(xs: Vec<i64>, pred: fn(i64) -> bool) -> bool`

- Effects: `pure`

#### `pub fn vec_all_i64(xs: Vec<i64>, pred: fn(i64) -> bool) -> bool`

- Effects: `pure`

#### `pub fn Deque<T>.new() -> Deque<T>`

- Effects: `uses [Alloc]`

#### `pub fn Deque<T>.len(self) -> usize`

- Effects: `pure`

#### `pub fn Deque<T>.is_empty(self) -> bool`

- Effects: `pure`

#### `pub fn Deque<T>.push_back(inout self, x: T)`

- Effects: `uses [Alloc]`

#### `pub fn Deque<T>.push_front(inout self, x: T)`

- Effects: `uses [Alloc]`

#### `pub fn Deque<T>.pop_front(inout self) -> Option<T>`

- Effects: `uses [Alloc]`

#### `pub fn Deque<T>.pop_back(inout self) -> Option<T>`

- Effects: `uses [Alloc]`

#### `pub fn Deque<T>.get(self, i: usize) -> Option<T>`

The value `i` places behind the first.

- Effects: `pure`

#### `pub fn Deque<T>.to_vec(self) -> Vec<T>`

All values, from the first to the last.

- Effects: `uses [Alloc]`

#### `pub fn Set<K>.new() -> Set<K>`

- Effects: `uses [Alloc]`

#### `pub fn Set<K>.len(self) -> usize`

- Effects: `pure`

#### `pub fn Set<K>.is_empty(self) -> bool`

- Effects: `pure`

#### `pub fn Set<K>.insert(inout self, x: K) -> bool`

Whether it was not in the set.

- Effects: `uses [Alloc]`

#### `pub fn Set<K>.contains(self, x: K) -> bool`

- Effects: `pure`

#### `pub fn Set<K>.remove(inout self, x: K) -> bool`

Whether it was in the set.

- Effects: `uses [Alloc]`

#### `pub fn Set<K>.to_vec(self) -> Vec<K>`

In the order in which they came; after a `remove` the last one has the place of the one that left.

- Effects: `uses [Alloc]`

#### `pub fn Set<K>.union(self, other: Set<K>) -> Set<K>`

- Effects: `uses [Alloc]`

#### `pub fn Set<K>.intersection(self, other: Set<K>) -> Set<K>`

- Effects: `uses [Alloc]`

#### `pub fn Vec<T>.first(self) -> Option<T>`

- Effects: `pure`

#### `pub fn Vec<T>.last(self) -> Option<T>`

- Effects: `pure`

#### `pub fn Vec<T, U>.map(self, f: fn(T) -> U) -> Vec<U>`

- Effects: `uses [Alloc]`

#### `pub fn Vec<T>.filter(self, keep: fn(T) -> bool) -> Vec<T>`

- Effects: `uses [Alloc]`

#### `pub fn Vec<T, A>.fold(self, start: A, f: fn(A, T) -> A) -> A`

f(f(f(start, self[0]), self[1]), ...)

- Effects: `pure`

#### `pub fn Vec<T>.any(self, test: fn(T) -> bool) -> bool`

- Effects: `pure`

#### `pub fn Vec<T>.all(self, test: fn(T) -> bool) -> bool`

- Effects: `pure`

#### `pub fn Vec<T>.find(self, test: fn(T) -> bool) -> Option<T>`

- Effects: `pure`

#### `pub fn Vec<T>.position(self, test: fn(T) -> bool) -> Option<usize>`

The index of the first value that passes the test.

- Effects: `pure`

#### `pub fn Vec<T>.contains(self, wanted: T) -> bool`

- Effects: `pure`

#### `pub fn Vec<T>.concat(self, b: Vec<T>) -> Vec<T>`

- Effects: `uses [Alloc]`

#### `pub fn Vec<T>.reverse(inout self)`

- Effects: `uses [Alloc]`

#### `pub fn Vec<T>.insert(inout self, at: usize, x: T)`

Puts `x` before the value at `at`, or at the end if `at` is the length.

- Effects: `uses [Alloc]`
- Contract: `contract` (1 require, 0 ensure)

#### `pub fn Vec<T>.sorted_by(self, less: fn(T, T) -> bool) -> Vec<T>`

Sorted by `less`, which says whether its first argument comes before its second. What is equal keeps
its order.

- Effects: `uses [Alloc]`

#### `pub fn Vec<T>.sorted(self) -> Vec<T>`

Sorted by `<`, which numbers, `char` and text have.

- Effects: `uses [Alloc]`

#### `pub fn ordered_map_new() -> OrderedMap`

- Effects: `uses [Alloc]`

#### `pub fn ordered_map_len(m: OrderedMap) -> usize`

- Effects: `pure`

#### `pub fn ordered_map_is_empty(m: OrderedMap) -> bool`

- Effects: `pure`

#### `pub fn ordered_map_set(inout m: OrderedMap, key: str, val: str)`

- Effects: `uses [Alloc]`

#### `pub fn ordered_map_get(m: OrderedMap, key: str) -> Option<String>`

- Effects: `uses [Alloc]`

#### `pub fn ordered_map_contains(m: OrderedMap, key: str) -> bool`

- Effects: `pure`

#### `pub fn ordered_map_remove(inout m: OrderedMap, key: str) -> bool`

- Effects: `pure`

#### `pub fn ordered_map_keys(m: OrderedMap) -> Vec<String>`

- Effects: `uses [Alloc]`

#### `pub fn string_set_new() -> StringSet`

- Effects: `uses [Alloc]`

#### `pub fn string_set_len(s: StringSet) -> usize`

- Effects: `pure`

#### `pub fn string_set_insert(inout s: StringSet, item: str) -> bool`

- Effects: `uses [Alloc]`

#### `pub fn string_set_contains(s: StringSet, item: str) -> bool`

- Effects: `pure`

#### `pub fn string_set_remove(inout s: StringSet, item: str) -> bool`

- Effects: `pure`

#### `pub fn string_set_union(a: StringSet, b: StringSet) -> StringSet`

- Effects: `uses [Alloc]`

#### `pub fn string_set_intersection(a: StringSet, b: StringSet) -> StringSet`

- Effects: `uses [Alloc]`

#### `pub fn sort_i64(xs: Vec<i64>) -> Vec<i64>`

- Effects: `uses [Alloc]`

#### `pub fn sort_strings(xs: Vec<String>) -> Vec<String>`

- Effects: `uses [Alloc]`

## std/compress

### Functions

#### `pub fn adler32(s: str) -> u32`

- Effects: `pure`

#### `pub fn compress_lz77(input: str) -> String`

- Effects: `uses [Alloc]`

#### `pub fn lz77_decompress_bounded(data: String, max_output_bytes: i64) -> Result<String, String>`

- Effects: `uses [Alloc]`

#### `pub fn decompress_lz77(compressed: str) -> Option<String>`

- Effects: `uses [Alloc]`

## std/core

### Functions

#### `pub fn is_ascii_digit(b: u8) -> bool`

- Effects: `pure`

#### `pub fn is_ascii_upper(b: u8) -> bool`

- Effects: `pure`

#### `pub fn is_ascii_lower(b: u8) -> bool`

- Effects: `pure`

#### `pub fn is_ascii_alpha(b: u8) -> bool`

- Effects: `pure`

#### `pub fn is_ascii_alnum(b: u8) -> bool`

- Effects: `pure`

#### `pub fn is_ascii_hex(b: u8) -> bool`

- Effects: `pure`

#### `pub fn is_ascii_whitespace(b: u8) -> bool`

- Effects: `pure`

#### `pub fn to_ascii_upper(b: u8) -> u8`

- Effects: `pure`

#### `pub fn to_ascii_lower(b: u8) -> u8`

- Effects: `pure`

#### `pub fn hex_digit_value(b: u8) -> i64`

- Effects: `pure`

#### `pub fn min_i64(a: i64, b: i64) -> i64`

- Effects: `pure`

#### `pub fn max_i64(a: i64, b: i64) -> i64`

- Effects: `pure`

#### `pub fn clamp_i64(val: i64, lo: i64, hi: i64) -> i64`

- Effects: `pure`
- Contract: `contract` (1 require, 1 ensure)

#### `pub fn abs_i64(x: i64) -> i64`

- Effects: `pure`
- Contract: `contract` (1 require, 1 ensure)

#### `pub fn signum_i64(x: i64) -> i64`

- Effects: `pure`

#### `pub fn gcd_i64(a: i64, b: i64) -> i64`

- Effects: `pure`
- Contract: `contract` (1 require, 1 ensure)

#### `pub fn lcm_i64(a: i64, b: i64) -> i64`

- Effects: `pure`

#### `pub fn pow_u64(base: u64, exp: u32) -> u64`

- Effects: `pure`

#### `pub fn is_power_of_two_u64(x: u64) -> bool`

- Effects: `pure`

#### `pub fn i64.abs(self) -> i64`

Traps for the smallest i64, whose positive value does not fit.

- Effects: `pure`

#### `pub fn i64.min(self, other: i64) -> i64`

- Effects: `pure`

#### `pub fn i64.max(self, other: i64) -> i64`

- Effects: `pure`

#### `pub fn usize.min(self, other: usize) -> usize`

- Effects: `pure`

#### `pub fn usize.max(self, other: usize) -> usize`

- Effects: `pure`

#### `pub fn f64.abs(self) -> f64`

- Effects: `pure`

#### `pub fn f64.min(self, other: f64) -> f64`

Of a number and what is not a number, the number.

- Effects: `pure`

#### `pub fn f64.max(self, other: f64) -> f64`

- Effects: `pure`

#### `pub fn f64.is_nan(self) -> bool`

- Effects: `pure`

#### `pub fn f64.is_infinite(self) -> bool`

- Effects: `pure`

#### `pub fn f64.is_finite(self) -> bool`

- Effects: `pure`

#### `pub fn f64.trunc(self) -> f64`

- Effects: `pure`

#### `pub fn f64.floor(self) -> f64`

- Effects: `pure`

#### `pub fn f64.ceil(self) -> f64`

- Effects: `pure`

#### `pub fn f64.round(self) -> f64`

Rounds to the nearest integer, halfway cases away from zero.

- Effects: `pure`

#### `pub fn f64.sqrt(self) -> f64`

IEEE 754 correctly rounded square root (0 ULP).

- Effects: `pure`

#### `pub fn f64.exp(self) -> f64`

- Effects: `pure`

#### `pub fn f64.log(self) -> f64`

Natural logarithm.

- Effects: `pure`

#### `pub fn f64.pow(self, exp: f64) -> f64`

- Effects: `pure`

#### `pub fn f64.sin(self) -> f64`

- Effects: `pure`

#### `pub fn f64.cos(self) -> f64`

- Effects: `pure`

#### `pub fn f64.tan(self) -> f64`

- Effects: `pure`

#### `pub fn f64.atan(self) -> f64`

- Effects: `pure`

#### `pub fn f64.atan2(self, x: f64) -> f64`

- Effects: `pure`

#### `pub fn f64.asin(self) -> f64`

- Effects: `pure`

#### `pub fn f64.acos(self) -> f64`

- Effects: `pure`

#### `pub fn f32.abs(self) -> f32`

- Effects: `pure`

#### `pub fn f32.min(self, other: f32) -> f32`

- Effects: `pure`

#### `pub fn f32.max(self, other: f32) -> f32`

- Effects: `pure`

#### `pub fn f32.is_nan(self) -> bool`

- Effects: `pure`

#### `pub fn f32.is_infinite(self) -> bool`

- Effects: `pure`

#### `pub fn f32.is_finite(self) -> bool`

- Effects: `pure`

#### `pub fn f32.trunc(self) -> f32`

- Effects: `pure`

#### `pub fn f32.floor(self) -> f32`

- Effects: `pure`

#### `pub fn f32.ceil(self) -> f32`

- Effects: `pure`

#### `pub fn f32.round(self) -> f32`

- Effects: `pure`

#### `pub fn f32.sqrt(self) -> f32`

- Effects: `pure`

#### `pub fn f32.exp(self) -> f32`

- Effects: `pure`

#### `pub fn f32.log(self) -> f32`

- Effects: `pure`

#### `pub fn f32.pow(self, exp: f32) -> f32`

- Effects: `pure`

#### `pub fn f32.sin(self) -> f32`

- Effects: `pure`

#### `pub fn f32.cos(self) -> f32`

- Effects: `pure`

#### `pub fn f32.tan(self) -> f32`

- Effects: `pure`

#### `pub fn f32.atan(self) -> f32`

- Effects: `pure`

#### `pub fn f32.atan2(self, x: f32) -> f32`

- Effects: `pure`

#### `pub fn f32.asin(self) -> f32`

- Effects: `pure`

#### `pub fn f32.acos(self) -> f32`

- Effects: `pure`

#### `pub fn Option<T, U>.map(self, f: fn(T) -> U) -> Option<U>`

- Effects: `pure`

#### `pub fn Option<T, U>.and_then(self, f: fn(T) -> Option<U>) -> Option<U>`

- Effects: `pure`

#### `pub fn Option<T>.filter(self, keep: fn(T) -> bool) -> Option<T>`

- Effects: `pure`

#### `pub fn Option<T, E>.ok_or(self, err: E) -> Result<T, E>`

`o.ok_or(MyErr.Missing)?` leaves a function that returns a Result.

- Effects: `pure`

#### `pub fn Option<T>.unwrap_or(self, other: T) -> T`

- Effects: `pure`

#### `pub fn Result<T, E>.is_ok(self) -> bool`

- Effects: `pure`

#### `pub fn Result<T, E>.is_err(self) -> bool`

- Effects: `pure`

#### `pub fn Result<T, E, U>.map(self, f: fn(T) -> U) -> Result<U, E>`

- Effects: `pure`

#### `pub fn Result<T, E, F>.map_err(self, f: fn(E) -> F) -> Result<T, F>`

- Effects: `pure`

#### `pub fn Result<T, E, U>.and_then(self, f: fn(T) -> Result<U, E>) -> Result<U, E>`

- Effects: `pure`

#### `pub fn Result<T, E>.unwrap_or(self, other: T) -> T`

- Effects: `pure`

#### `pub fn Result<T, E>.ok(self) -> Option<T>`

Drops the error.

- Effects: `pure`

#### `pub fn is_sorted_i64(xs: Slice<i64>) -> bool`

- Effects: `pure`

#### `pub fn binary_search_i64(xs: Slice<i64>, target: i64) -> i64`

- Effects: `pure`

#### `pub fn lower_bound_i64(xs: Slice<i64>, target: i64) -> i64`

- Effects: `pure`

## std/crypto

### Functions

#### `pub fn x25519(secret: str, public: str) -> Option<String>`

The secret that two sides share: each uses its own secret and the public key of the other. Both have 32
bytes. None if the public key is one of the few that give the same result for every secret. Use the result
as the input of `hkdf_sha256`, not as a key.

- Effects: `uses [Alloc]`

#### `pub fn x25519_public(secret: str) -> Option<String>`

The public key for a secret of 32 random bytes.

- Effects: `uses [Alloc]`

#### `pub fn ed25519_public(seed: str) -> Option<String>`

The public key for a seed of 32 random bytes, which is the secret key.

- Effects: `uses [Alloc]`

#### `pub fn ed25519_sign(seed: str, msg: str) -> Option<String>`

A signature of 64 bytes.

- Effects: `uses [Alloc]`

#### `pub fn ed25519_verify(public: str, msg: str, signature: str) -> bool`

Whether the owner of `public` signed exactly this message.

- Effects: `uses [Alloc]`

#### `pub fn crc32(s: str) -> u32`

- Effects: `pure`

#### `pub fn pbkdf2_hmac_sha256_hex(password: str, salt: str, iterations: i64, dk_len: i64) -> String`

- Effects: `uses [Alloc]`

#### `pub fn chacha20_xor(key: Vec<u8>, counter: u32, nonce: Vec<u8>, input: str) -> String`

- Effects: `uses [Alloc]`

#### `pub fn chacha20_poly1305_seal(key: str, nonce: str, plain: str, aad: str) -> Option<String>`

Encrypts `plain` and protects it and `aad` against changes: the ciphertext and a tag of 16 bytes. The key
has 32 bytes and the nonce 12, otherwise None. Never use a nonce twice with one key: that gives away both
messages and lets others forge new ones.

- Effects: `uses [Alloc]`

#### `pub fn chacha20_poly1305_open(key: str, nonce: str, sealed: str, aad: str) -> Option<String>`

The plain text, or None if anything was changed or the key is not the right one.

- Effects: `uses [Alloc]`

#### `pub fn sha256_bytes(msg: str) -> Vec<u8>`

- Effects: `uses [Alloc]`

#### `pub fn sha256_hex(msg: str) -> String`

- Effects: `uses [Alloc]`

#### `pub fn hmac_sha256_hex(key: str, msg: str) -> String`

- Effects: `uses [Alloc]`

#### `pub fn hmac_sha256(key: str, msg: str) -> String`

HMAC-SHA-256 (RFC 2104), as 32 bytes.

- Effects: `uses [Alloc]`

#### `pub fn hkdf_sha256(secret: str, salt: str, info: str, len: usize) -> Option<String>`

Makes keys of any length from a secret that is not a password (RFC 5869): `info` tells what a key is for,
so that one secret gives a different key for each use. None for more than 8160 bytes.

- Effects: `uses [Alloc]`

#### `pub fn sha512(msg: str) -> String`

The 64 bytes of the hash.

- Effects: `uses [Alloc]`

#### `pub fn sha512_hex(msg: str) -> String`

- Effects: `uses [Alloc]`

#### `pub fn ct_eq_str(a: str, b: str) -> bool`

- Effects: `pure`

#### `pub fn random_bytes(n: usize) -> String`

Random bytes, for keys and nonces.

- Effects: `uses [Alloc, Rand]`

#### `pub fn random_hex(byte_len: i64) -> String`

- Effects: `uses [Alloc, Rand]`

## std/csv

### Structs

#### `pub struct CsvRow`

- `cols: Vec<String>`

### Functions

#### `pub fn csv_parse_line_bounded(line: str, max_fields: usize) -> Option<Vec<String>>`

- Effects: `uses [Alloc]`

#### `pub fn csv_parse_line(line: str) -> Vec<String>`

- Effects: `uses [Alloc]`

#### `pub fn csv_format_row(fields: Vec<String>) -> String`

- Effects: `uses [Alloc]`

#### `pub fn csv_parse_table_bounded(src: str, max_rows: usize, max_fields: usize) -> Option<Vec<CsvRow>>`

- Effects: `uses [Alloc]`

#### `pub fn csv_parse_table(src: str) -> Vec<CsvRow>`

- Effects: `uses [Alloc]`

#### `pub fn csv_format_table(rows: Vec<CsvRow>) -> String`

- Effects: `uses [Alloc]`

## std/db

### Structs

#### `pub struct Db`

- `kv: KvStore`

#### `pub struct DbRecord`

- `collection: String`
- `id: String`
- `doc: String`

### Functions

#### `pub fn db_open(path: str) -> Db`

- Effects: `uses [Alloc, Fs]`

#### `pub fn db_put(inout db: Db, collection: str, id: str, doc: str) -> Result<(), IoErr>`

- Effects: `uses [Alloc, Fs]`

#### `pub fn db_get(db: Db, collection: str, id: str) -> Option<String>`

- Effects: `uses [Alloc]`

#### `pub fn db_delete(inout db: Db, collection: str, id: str) -> Result<(), IoErr>`

- Effects: `uses [Alloc, Fs]`

#### `pub fn db_list_collection(db: Db, collection: str) -> Vec<DbRecord>`

- Effects: `uses [Alloc]`

#### `pub fn db_find_containing(db: Db, collection: str, needle: str) -> Vec<DbRecord>`

- Effects: `uses [Alloc]`

#### `pub fn db_count(db: Db, collection: str) -> i64`

- Effects: `uses [Alloc]`

#### `pub fn db_compact(inout db: Db) -> Result<(), IoErr>`

- Effects: `uses [Alloc, Fs]`

## std/fs

### Functions

#### `pub fn fs_exists(path: str) -> bool`

- Effects: `uses [Fs]`

#### `pub fn fs_is_dir(path: str) -> bool`

- Effects: `uses [Fs]`

#### `pub fn fs_read_text(path: str) -> Result<String, IoErr>`

- Effects: `uses [Alloc, Fs]`

#### `pub fn fs_write_text(path: str, content: str) -> Result<(), IoErr>`

- Effects: `uses [Fs]`

#### `pub fn fs_append_text(path: str, content: str) -> Result<(), IoErr>`

- Effects: `uses [Fs]`

#### `pub fn fs_create_new(path: str, content: str) -> Result<(), IoErr>`

Writes a file that must not be there yet. Only the user may read it.

- Effects: `uses [Fs]`

#### `pub fn fs_read_part(path: str, from: i64, most: usize) -> Result<String, IoErr>`

At most `most` bytes from the byte `from` on; fewer only at the end of the file. A part can begin
or end inside a character.

- Effects: `uses [Alloc, Fs]`

#### `pub fn fs_rename(src: str, dst: str) -> Result<(), IoErr>`

Moves a file or a directory. A file that has the name `dst` already is replaced.

- Effects: `uses [Fs]`

#### `pub fn fs_size(path: str) -> Result<i64, IoErr>`

- Effects: `uses [Fs]`

#### `pub fn fs_modified_ms(path: str) -> Result<i64, IoErr>`

When the content last changed, in milliseconds since 1970.

- Effects: `uses [Fs]`

#### `pub fn fs_mode(path: str) -> Result<i64, IoErr>`

Who may do what, as the number of `chmod`: 420 is 644 in octal. Windows knows only whether the
file may be written.

- Effects: `uses [Fs]`

#### `pub fn fs_set_mode(path: str, mode: i64) -> Result<(), IoErr>`

- Effects: `uses [Fs]`

#### `pub fn fs_create_temp(prefix: str, content: str) -> Result<String, IoErr>`

Makes a new file with a name nobody can guess, and gives its path. The caller removes it.

- Effects: `uses [Alloc, Env, Fs, Rand]`

#### `pub fn fs_ensure_dir(path: str) -> Result<(), IoErr>`

- Effects: `uses [Fs]`

#### `pub fn fs_remove_file(path: str) -> Result<(), IoErr>`

- Effects: `uses [Fs]`

#### `pub fn fs_remove_dir(path: str) -> Result<(), IoErr>`

- Effects: `uses [Fs]`

#### `pub fn fs_list_dir(path: str) -> Result<Vec<String>, IoErr>`

- Effects: `uses [Alloc, Fs]`

#### `pub fn fs_read_lines(path: str) -> Result<Vec<String>, IoErr>`

- Effects: `uses [Alloc, Fs]`

#### `pub fn fs_write_lines(path: str, lines: Vec<String>) -> Result<(), IoErr>`

- Effects: `uses [Alloc, Fs]`

#### `pub fn fs_copy_file(src: str, dst: str) -> Result<(), IoErr>`

- Effects: `uses [Alloc, Fs]`

#### `pub fn fs_walk_files(dir: str) -> Vec<String>`

- Effects: `uses [Alloc, Fs]`

## std/http

### Structs

#### `pub struct HpackDecoder`

#### `pub struct HpackEncoder`

#### `pub struct RouteMatch`

- `matched: bool`
- `params: Map<String, String>`

#### `pub struct HttpLimits`

A server for HTTP/1.1 and HTTP/2; `https_listen` in `std/tls` makes one with TLS. Each connection, and each
request of HTTP/2, is a task of one thread. For more threads, give each a call of `http_serve` with
the same server.

- `head: usize`
- `idle_ms: i64`
- `connections: i64`
- `streams: i64`

#### `pub struct HttpServer`

#### `pub struct HttpExchange`

One request and its answer. The handler reads the body with `http_next` or `http_body`, and answers
with `http_reply`, or with `http_start` and `http_write` piece by piece. The path of `CONNECT` is the
address that a client of a proxy wants, as in `example.com:443`; `http_tunnel` leads there.

- `method: String`
- `path: String`
- `headers: Vec<HttpHeader>`

#### `pub struct SplitUrl`

- `path: String`
- `query: String`

### Functions

#### `pub fn http_format_get_request(host: str, path: str) -> String`

- Effects: `uses [Alloc]`

#### `pub fn http_format_request(method: str, host: str, path: str, content_type: str, body: str) -> String`

- Effects: `uses [Alloc]`

#### `pub fn http_format_cors_response(status: i64, content_type: str, body: str, allow_origin: str) -> String`

- Effects: `uses [Alloc]`

#### `pub fn http_read_response(fd: i32) -> HttpResponse`

- Effects: `uses [Alloc, Net]`

#### `pub fn http_get(host: str, port: i32, path: str) -> HttpResponse`

- Effects: `uses [Alloc, Net]`

#### `pub fn http_post(host: str, port: i32, path: str, content_type: str, body: str) -> HttpResponse`

- Effects: `uses [Alloc, Net]`

#### `pub fn http_pool_send(p: ConnPool, method: str, path: str, headers: Vec<HttpHeader>, body: str, max: usize) -> HttpResponse`

Requests over connections that stay open. Tasks and threads can share a pool.
An answer that is not complete has `ok: false`, as with `http_get`.

- Effects: `uses [Alloc, Async, Net]`

#### `pub fn http_ask(fd: i32, host: str, method: str, path: str, headers: Vec<HttpHeader>, body: str, max: usize) -> HttpResponse`

One request over a connection that is there already, for example one with TLS. The caller closes it.

- Effects: `uses [Alloc, Net]`

#### `pub fn http_pool_get(p: ConnPool, path: str) -> HttpResponse`

- Effects: `uses [Alloc, Async, Net]`

#### `pub fn route_match(pattern: str, path: str) -> RouteMatch`

- Effects: `uses [Alloc]`

#### `pub fn http_default_limits() -> HttpLimits`

- Effects: `pure`

#### `pub fn http_listen(host: str, port: i32, limits: HttpLimits) -> Result<HttpServer, IoErr>`

Listens on an address such as "127.0.0.1" or "0.0.0.0". Port 0 takes a free one.

- Effects: `uses [Alloc, Net]`

#### `pub fn http_listen_on(fd: i32, limits: HttpLimits) -> HttpServer`

A server on a listener that is there already, for example one with TLS. `http_close` closes it.

- Effects: `uses [Alloc, Net]`

#### `pub fn http_port(server: HttpServer) -> i32`

- Effects: `uses [Net]`

#### `pub fn http_stop(server: HttpServer)`

Ends every `http_serve` of this server within moments: requests that run come to their end, idle
connections close.

- Effects: `pure`

#### `pub fn http_serve(server: HttpServer, handler: fn(HttpExchange) -> HttpExchange)`

Answers requests until `http_stop`. The last call to return is the time for `http_close`.

- Effects: `uses [Alloc, Async, Clock, Net]`

#### `pub fn http_close(server: HttpServer)`

- Effects: `uses [Net]`

#### `pub fn http_next(inout x: HttpExchange) -> Result<String, IoErr>`

The next part of the request body, as it comes in; empty at its end.

- Effects: `uses [Alloc, Net]`

#### `pub fn http_body(inout x: HttpExchange, max: usize) -> Result<String, IoErr>`

The whole request body, or an error if it is longer than `max` bytes.

- Effects: `uses [Alloc, Net]`

#### `pub fn http_put_header(inout x: HttpExchange, name: str, value: str) -> bool`

Adds a header to the answer. Call it before `http_reply` or `http_start`. False if the name or the
value cannot be in a header, or if the server sets this one itself.

- Effects: `uses [Alloc]`

#### `pub fn http_reply(inout x: HttpExchange, status: i64, content_type: str, body: str) -> Result<(), IoErr>`

Answers with a whole body.

- Effects: `uses [Alloc, Net]`

#### `pub fn http_start(inout x: HttpExchange, status: i64, content_type: str) -> Result<(), IoErr>`

Starts an answer that goes on with `http_write`. It ends when the handler returns.

- Effects: `uses [Alloc, Net]`

#### `pub fn http_write(inout x: HttpExchange, part: str) -> Result<(), IoErr>`

Sends a part of the answer now. Waits if the client does not keep up. After an error the client has
gone, and the handler can stop.

- Effects: `uses [Alloc, Net]`

#### `pub fn http_tunnel(inout x: HttpExchange, to: i32) -> Result<(), IoErr>`

Lets a proxy answer `CONNECT`: sends status 200, and passes the bytes of the client on to the connection
`to`, and back, from the moment the handler returns. It closes `to` at the end, also after an error.
The program decides which addresses a client may reach.

- Effects: `uses [Alloc, Net]`

#### `pub fn url_encode(s: str) -> String`

- Effects: `uses [Alloc]`

#### `pub fn url_decode(s: str) -> String`

- Effects: `uses [Alloc]`

#### `pub fn split_path_and_query(target: str) -> SplitUrl`

- Effects: `uses [Alloc]`

#### `pub fn parse_query_string(qs: str) -> Map<String, String>`

- Effects: `uses [Alloc]`

## std/jwt

### Structs

#### `pub struct JwtVerifyResult`

- `valid: bool`
- `header_json: String`
- `payload_json: String`
- `error: String`

### Functions

#### `pub fn base64url_encode_bytes(bytes: Vec<u8>) -> String`

- Effects: `uses [Alloc]`

#### `pub fn base64url_encode_str(s: str) -> String`

- Effects: `uses [Alloc]`

#### `pub fn base64url_decode_str(s: str) -> Option<String>`

- Effects: `uses [Alloc]`

#### `pub fn jwt_sign_hs256(payload_json: str, secret: str) -> String`

- Effects: `uses [Alloc]`

#### `pub fn jwt_verify_hs256(token: str, secret: str) -> JwtVerifyResult`

- Effects: `uses [Alloc]`

#### `pub fn jwt_verify_hs256_strict(token: str, secret: str, now_unix: i64) -> JwtVerifyResult`

- Effects: `uses [Alloc]`

## std/kv

### Structs

#### `pub struct KvStore`

- `path: String`
- `data: Map<String, String>`
- `keys: Vec<String>`
- `recovered_corrupt: i64`

### Functions

#### `pub fn kv_open(path: str) -> KvStore`

- Effects: `uses [Alloc, Fs]`

#### `pub fn kv_put(inout db: KvStore, key: str, val: str) -> Result<(), IoErr>`

- Effects: `uses [Alloc, Fs]`

#### `pub fn kv_get(db: KvStore, key: str) -> Option<String>`

- Effects: `uses [Alloc]`

#### `pub fn kv_delete(inout db: KvStore, key: str) -> Result<(), IoErr>`

- Effects: `uses [Alloc, Fs]`

#### `pub fn kv_len(db: KvStore) -> i64`

- Effects: `pure`

#### `pub fn kv_compact(inout db: KvStore) -> Result<(), IoErr>`

- Effects: `uses [Alloc, Fs]`

## std/log

### Structs

#### `pub struct LogField`

- `key: String`
- `val: String`

### Enums

#### `pub enum LogLevel`

- `Debug`
- `Info`
- `Warn`
- `Error`

### Functions

#### `pub fn log_level_rank(lvl: LogLevel) -> i64`

- Effects: `pure`

#### `pub fn log_level_name(lvl: LogLevel) -> String`

- Effects: `uses [Alloc]`

#### `pub fn log_should_emit(lvl: LogLevel, min_lvl: LogLevel) -> bool`

- Effects: `pure`

#### `pub fn log_format_text(lvl: LogLevel, target: str, msg: str) -> String`

- Effects: `uses [Alloc]`

#### `pub fn log_format_json(lvl: LogLevel, target: str, msg: str, fields: Vec<LogField>) -> String`

- Effects: `uses [Alloc]`

#### `pub fn log_emit(lvl: LogLevel, min_lvl: LogLevel, target: str, msg: str)`

- Effects: `uses [Alloc, Io]`

## std/net

### Structs

#### `pub struct HttpHeader`

- `name: String`
- `value: String`

#### `pub struct HttpRequest`

- `ok: bool`
- `method: String`
- `path: String`
- `version: String`
- `headers: Vec<HttpHeader>`
- `body: String`

#### `pub struct HttpResponse`

- `ok: bool`
- `status: i64`
- `reason: String`
- `headers: Vec<HttpHeader>`
- `body: String`

#### `pub struct ConnPool`

Connections to one server that several tasks or threads share, for HTTP, databases and the like.

### Functions

#### `pub fn http_status_reason(status: i64) -> String`

- Effects: `uses [Alloc]`

#### `pub fn http_parse_request(raw: str) -> HttpRequest`

A whole request. Its body, and what it says about the length, is 4 MiB at most.

- Effects: `uses [Alloc]`

#### `pub fn http_parse_request_head(raw: str) -> HttpRequest`

For servers that read the body themselves, with a limit of their own: any length is fine.

- Effects: `uses [Alloc]`

#### `pub fn http_format_response(status: i64, content_type: str, body: str) -> String`

- Effects: `uses [Alloc]`

#### `pub fn http_parse_response(raw: str) -> HttpResponse`

- Effects: `uses [Alloc]`

#### `pub fn http_get_header(headers: Vec<HttpHeader>, name: str) -> Option<String>`

- Effects: `uses [Alloc]`

#### `pub fn conn_pool_new(host: str, port: i32, max: i64) -> ConnPool`

- Effects: `uses [Alloc, Net]`

#### `pub fn conn_pool_of(name: str, max: i64, open: fn() -> Result<i32, IoErr>) -> ConnPool`

Like `conn_pool_new`, for connections that `open` makes. `name` is what `conn_pool_host` gives.

- Effects: `uses [Alloc]`

#### `pub fn conn_pool_take(p: ConnPool, is_fresh: bool) -> Result<i32, IoErr>`

A connection, which `conn_pool_give` has to get back. Waits while all of them are in use. The server
may have closed one that was idle; with `is_fresh` it is a new one.

- Effects: `uses [Alloc, Net]`

#### `pub fn conn_pool_give(p: ConnPool, fd: i32, is_ok: bool)`

Without `is_ok` the connection is closed, for example when an answer was read only in part.

- Effects: `uses [Alloc, Net]`

#### `pub fn conn_pool_close(p: ConnPool)`

Closes the idle connections, and the others when they come back.

- Effects: `uses [Net]`

#### `pub fn conn_pool_host(p: ConnPool) -> String`

- Effects: `uses [Alloc]`

#### `pub fn tcp_listen_ephemeral(host: str) -> Result<i32, IoErr>`

- Effects: `uses [Net]`

#### `pub fn tcp_local_port(fd: i32) -> i32`

- Effects: `uses [Net]`

#### `pub fn tcp_connect(host: str, port: i32) -> Result<i32, IoErr>`

- Effects: `uses [Net]`

#### `pub fn tcp_accept(listener_fd: i32) -> Result<i32, IoErr>`

- Effects: `uses [Net]`

#### `pub fn tcp_write_all(fd: i32, data: str) -> Result<i64, IoErr>`

- Effects: `uses [Net]`

#### `pub fn tcp_read_chunk(fd: i32, max_bytes: i64) -> Result<String, IoErr>`

- Effects: `uses [Alloc, Net]`

#### `pub fn tcp_shutdown(fd: i32, is_write: bool)`

Ends one direction of a connection. With `is_write` the other side sees the end of the data; otherwise
a read here that waits sees it.

- Effects: `uses [Net]`

#### `pub fn tcp_close(fd: i32)`

- Effects: `uses [Net]`

## std/path

### Functions

#### `pub fn path_is_abs(p: str) -> bool`

- Effects: `pure`

#### `pub fn path_join(a: str, b: str) -> String`

- Effects: `uses [Alloc]`

#### `pub fn path_normalize(p: str) -> String`

- Effects: `uses [Alloc]`

#### `pub fn path_parent(p: str) -> String`

- Effects: `uses [Alloc]`

#### `pub fn path_file_name(p: str) -> String`

- Effects: `uses [Alloc]`

#### `pub fn path_extension(p: str) -> String`

- Effects: `uses [Alloc]`

#### `pub fn path_stem(p: str) -> String`

- Effects: `uses [Alloc]`

#### `pub fn path_with_extension(p: str, ext: str) -> String`

- Effects: `uses [Alloc]`

#### `pub fn path_safe_join(base_dir: str, user_rel: str) -> Option<String>`

`None` if `user_rel` would lead out of `base_dir`, on any system: a drive or a backslash does so on
Windows, so both are refused everywhere.

- Effects: `uses [Alloc]`

## std/regex

### Structs

#### `pub struct RegexMatch`

- `matched: bool`
- `start: i64`
- `end: i64`
- `text: String`

### Functions

#### `pub fn regex_is_valid(pattern: str) -> bool`

False if the other functions would find nothing with this pattern because it has a mistake.

- Effects: `uses [Alloc]`

#### `pub fn regex_captures(pattern: str, text: str) -> Vec<RegexMatch>`

The first match, and after it what each group `(...)` of the pattern matched last. A group that took no
part has `matched: false`; a round of a repetition that takes nothing does not count. Empty if nothing
matches. `(?:...)` is no group.

- Effects: `uses [Alloc]`

#### `pub fn regex_replace_all(pattern: str, text: str, with: str) -> String`

The text with `with` in the place of each match. In `with`, `$1` is what the first group matched, `$0`
the whole match, `${1}` the same before a digit, and `$$` a dollar sign.

- Effects: `uses [Alloc]`

#### `pub fn regex_split(pattern: str, text: str) -> Vec<String>`

What lies between the matches. An empty match at the start or the end divides nothing.

- Effects: `uses [Alloc]`

#### `pub fn regex_is_match(pattern: str, text: str) -> bool`

- Effects: `uses [Alloc]`

#### `pub fn regex_find(pattern: str, text: str) -> RegexMatch`

- Effects: `uses [Alloc]`

#### `pub fn regex_find_all(pattern: str, text: str) -> Vec<String>`

- Effects: `uses [Alloc]`

## std/sync

### Functions

#### `pub fn atomic_counter_new(initial: i64) -> AtomicI64`

- Effects: `uses [Alloc]`

#### `pub fn atomic_load(a: AtomicI64) -> i64`

- Effects: `pure`

#### `pub fn atomic_store(a: AtomicI64, val: i64)`

- Effects: `pure`

#### `pub fn atomic_inc(a: AtomicI64) -> i64`

- Effects: `pure`

#### `pub fn atomic_dec(a: AtomicI64) -> i64`

- Effects: `pure`

#### `pub fn atomic_add(a: AtomicI64, delta: i64) -> i64`

- Effects: `pure`

#### `pub fn atomic_cas(a: AtomicI64, expected: i64, desired: i64) -> bool`

- Effects: `pure`

#### `pub fn mutex_counter_new(initial: i64) -> MutexI64`

- Effects: `uses [Alloc]`

#### `pub fn mutex_get(m: MutexI64) -> i64`

- Effects: `pure`

#### `pub fn mutex_set(m: MutexI64, val: i64)`

- Effects: `pure`

#### `pub fn mutex_add(m: MutexI64, delta: i64) -> i64`

- Effects: `pure`

#### `pub fn chan_new() -> ChanI64`

- Effects: `uses [Alloc]`

#### `pub fn chan_send(c: ChanI64, val: i64) -> bool`

- Effects: `uses [Alloc]`

#### `pub fn chan_try_recv(c: ChanI64) -> Option<i64>`

- Effects: `pure`

#### `pub fn chan_recv(c: ChanI64) -> Option<i64>`

- Effects: `pure`

#### `pub fn chan_close(c: ChanI64)`

- Effects: `pure`

#### `pub fn chan_len(c: ChanI64) -> usize`

- Effects: `pure`

#### `pub fn chan_drain_all(c: ChanI64) -> Vec<i64>`

- Effects: `uses [Alloc]`

#### `pub fn chan_str_new() -> ChanStr`

- Effects: `uses [Alloc]`

#### `pub fn chan_str_send(c: ChanStr, val: String) -> bool`

- Effects: `uses [Alloc]`

#### `pub fn chan_str_try_recv(c: ChanStr) -> Option<String>`

- Effects: `pure`

#### `pub fn chan_str_recv(c: ChanStr) -> Option<String>`

- Effects: `pure`

#### `pub fn chan_str_close(c: ChanStr)`

- Effects: `pure`

#### `pub fn chan_str_len(c: ChanStr) -> usize`

- Effects: `pure`

#### `pub fn chan_str_drain_all(c: ChanStr) -> Vec<String>`

- Effects: `uses [Alloc]`

## std/testing

### Structs

#### `pub struct I64Pair`

- `a: i64`
- `b: i64`

### Functions

#### `pub fn assert_true(cond: bool)`

- Effects: `pure`

#### `pub fn assert_false(cond: bool)`

- Effects: `pure`

#### `pub fn assert_eq_i64(actual: i64, expected: i64)`

- Effects: `pure`

#### `pub fn assert_ne_i64(actual: i64, unexpected: i64)`

- Effects: `pure`

#### `pub fn assert_eq_u64(actual: u64, expected: u64)`

- Effects: `pure`

#### `pub fn assert_eq_str(actual: str, expected: str)`

- Effects: `pure`

#### `pub fn assert_ne_str(actual: str, unexpected: str)`

- Effects: `pure`

#### `pub fn assert_str_contains(haystack: str, needle: str)`

- Effects: `pure`

#### `pub fn prop_find_i64(seed: u64, runs: usize, prop: fn(i64) -> bool) -> Option<i64>`

A failing input close to 0, or None if every run passed.

- Effects: `uses [Alloc]`

#### `pub fn prop_find_i64_pair(seed: u64, runs: usize, prop: fn(i64, i64) -> bool) -> Option<I64Pair>`

- Effects: `uses [Alloc]`

#### `pub fn prop_find_vec_i64(seed: u64, runs: usize, prop: fn(Vec<i64>) -> bool) -> Option<Vec<i64>>`

Lists of up to 32 values, starting with the empty one. Half of the lists use only a few
small values, so equal elements occur.

- Effects: `uses [Alloc]`

#### `pub fn prop_find_str(seed: u64, runs: usize, prop: fn(str) -> bool) -> Option<String>`

Valid UTF-8 texts of up to 32 characters, starting with the empty one.

- Effects: `uses [Alloc]`

#### `pub fn prop_check_i64(runs: usize, prop: fn(i64) -> bool)`

- Effects: `uses [Alloc]`

#### `pub fn prop_check_i64_pair(runs: usize, prop: fn(i64, i64) -> bool)`

- Effects: `uses [Alloc]`

#### `pub fn prop_check_vec_i64(runs: usize, prop: fn(Vec<i64>) -> bool)`

- Effects: `uses [Alloc]`

#### `pub fn prop_check_str(runs: usize, prop: fn(str) -> bool)`

- Effects: `uses [Alloc]`

## std/text

### Structs

#### `pub struct JsonVal`

- `kind: JsonKind`
- `bool_val: bool`
- `num_str: String`
- `str_val: String`
- `child_start: i64`
- `child_len: i64`

#### `pub struct JsonDoc`

- `ok: bool`
- `error: String`
- `root: i64`
- `vals: Vec<JsonVal>`
- `child_ids: Vec<i64>`
- `obj_keys: Vec<String>`

### Enums

#### `pub enum JsonKind`

- `Null`
- `Bool`
- `Number`
- `String`
- `Array`
- `Object`

### Functions

#### `pub fn hex_encode(s: str) -> String`

- Effects: `uses [Alloc]`

#### `pub fn hex_decode(hex: str) -> Option<String>`

- Effects: `uses [Alloc]`

#### `pub fn base64_encode(s: str) -> String`

- Effects: `uses [Alloc]`

#### `pub fn base64_decode(b64: str) -> Option<String>`

- Effects: `uses [Alloc]`

#### `pub fn json_escape(s: str) -> String`

- Effects: `uses [Alloc]`

#### `pub fn json_parse(src: str) -> JsonDoc`

- Effects: `uses [Alloc]`

#### `pub fn json_stringify(doc: JsonDoc, idx: i64) -> String`

- Effects: `uses [Alloc]`

#### `pub fn str.find(self, what: str) -> Option<usize>`

Where `what` starts for the first time.

- Effects: `pure`

#### `pub fn str.split(self, sep: str) -> Vec<String>`

The parts between the separators. An empty separator gives each character.

- Effects: `uses [Alloc]`

#### `pub fn str.lines(self) -> Vec<String>`

The lines without their ends, "\n" or "\r\n". The end of the last line may be missing.

- Effects: `uses [Alloc]`

#### `pub fn str.replace(self, from: str, to: str) -> String`

- Effects: `uses [Alloc]`

#### `pub fn str.repeat(self, count: usize) -> String`

- Effects: `uses [Alloc]`

#### `pub fn str.to_upper(self) -> String`

- Effects: `uses [Alloc]`

#### `pub fn str.to_lower(self) -> String`

- Effects: `uses [Alloc]`

#### `pub fn str.pad_left(self, width: usize, fill: char) -> String`

Pads on the left with `fill` until at least `width` characters wide.

- Effects: `uses [Alloc]`

#### `pub fn str.pad_right(self, width: usize, fill: char) -> String`

Pads on the right with `fill` until at least `width` characters wide.

- Effects: `uses [Alloc]`

#### `pub fn i64.to_hex(self) -> String`

- Effects: `uses [Alloc]`

#### `pub fn i64.to_bin(self) -> String`

- Effects: `uses [Alloc]`

#### `pub fn u64.to_hex(self) -> String`

- Effects: `uses [Alloc]`

#### `pub fn u64.to_bin(self) -> String`

- Effects: `uses [Alloc]`

#### `pub fn i32.to_hex(self) -> String`

- Effects: `uses [Alloc]`

#### `pub fn i32.to_bin(self) -> String`

- Effects: `uses [Alloc]`

#### `pub fn u32.to_hex(self) -> String`

- Effects: `uses [Alloc]`

#### `pub fn u32.to_bin(self) -> String`

- Effects: `uses [Alloc]`

#### `pub fn usize.to_hex(self) -> String`

- Effects: `uses [Alloc]`

#### `pub fn usize.to_bin(self) -> String`

- Effects: `uses [Alloc]`

#### `pub fn u8.to_hex(self) -> String`

- Effects: `uses [Alloc]`

#### `pub fn u8.to_bin(self) -> String`

- Effects: `uses [Alloc]`

#### `pub fn f64.to_fixed(self, places: usize) -> String`

- Effects: `uses [Alloc]`

#### `pub fn f32.to_fixed(self, places: usize) -> String`

- Effects: `uses [Alloc]`

#### `pub fn Vec.join(self, sep: str) -> String`

- Effects: `uses [Alloc]`

#### `pub fn str_starts_with(s: str, prefix: str) -> bool`

- Effects: `pure`

#### `pub fn str_ends_with(s: str, suffix: str) -> bool`

- Effects: `pure`

#### `pub fn str_index_of(hay: str, needle: str) -> i64`

- Effects: `pure`

#### `pub fn str_contains(hay: str, needle: str) -> bool`

- Effects: `pure`

#### `pub fn str_trim_ascii(s: str) -> String`

- Effects: `uses [Alloc]`

#### `pub fn str_split(s: str, sep: str) -> Vec<String>`

The parts between the separators. An empty separator gives each character.

- Effects: `uses [Alloc]`

#### `pub fn str_join(parts: Vec<String>, sep: str) -> String`

- Effects: `uses [Alloc]`

#### `pub fn str_replace(s: str, from: str, to: str) -> String`

- Effects: `uses [Alloc]`

#### `pub fn str_repeat(s: str, count: i64) -> String`

- Effects: `uses [Alloc]`

#### `pub fn str_to_upper_ascii(s: str) -> String`

- Effects: `uses [Alloc]`

#### `pub fn str_to_lower_ascii(s: str) -> String`

- Effects: `uses [Alloc]`

#### `pub fn str_to_upper(s: str) -> String`

Full Unicode 17.0.0 uppercase conversion (including 1-to-many SpecialCasing such as "ß" -> "SS").

- Effects: `uses [Alloc]`

#### `pub fn str_to_lower(s: str) -> String`

Full Unicode 17.0.0 lowercase conversion (including SpecialCasing such as "İ" -> "i\u0307").

- Effects: `uses [Alloc]`

## std/time

### Structs

#### `pub struct UtcDateTime`

- `year: i64`
- `month: i64`
- `day: i64`
- `hour: i64`
- `minute: i64`
- `second: i64`
- `millis: i64`

### Functions

#### `pub fn now_unix_ms() -> i64`

- Effects: `uses [Clock]`

#### `pub fn monotonic_ns() -> i64`

- Effects: `uses [Clock]`

#### `pub fn sleep_ms(ms: i64)`

- Effects: `uses [Clock]`

#### `pub fn elapsed_ms(start_ns: i64, end_ns: i64) -> i64`

- Effects: `pure`

#### `pub fn format_duration_ms(ms: i64) -> String`

- Effects: `uses [Alloc]`

#### `pub fn unix_ms_to_utc(unix_ms: i64) -> UtcDateTime`

- Effects: `pure`

#### `pub fn format_unix_ms_iso8601(unix_ms: i64) -> String`

- Effects: `uses [Alloc]`

#### `pub fn format_unix_ms_offset(unix_ms: i64, offset_s: i64) -> String`

The time as clocks show it that are `offset_s` seconds ahead of UTC, such as
`2024-02-29T13:34:56+01:00`.

- Effects: `uses [Alloc]`

#### `pub fn utc_offset_s(unix_ms: i64) -> i64`

How far the clocks here are ahead of UTC at that time.

- Effects: `uses [Clock]`

#### `pub fn format_unix_ms_local(unix_ms: i64) -> String`

- Effects: `uses [Alloc, Clock]`

#### `pub fn unix_ms_to_local(unix_ms: i64) -> UtcDateTime`

What clocks and calendars here show at that time.

- Effects: `uses [Clock]`

#### `pub fn utc_to_unix_ms(dt: UtcDateTime) -> i64`

- Effects: `pure`

#### `pub fn local_to_unix_ms(dt: UtcDateTime) -> i64`

The time at which clocks here show `dt`. Where they are put back, one of the two times.

- Effects: `uses [Clock]`

#### `pub fn days_in_month(year: i64, month: i64) -> i64`

- Effects: `pure`

#### `pub fn day_of_week(unix_ms: i64) -> i64`

1 is Monday and 7 is Sunday, in UTC.

- Effects: `pure`

#### `pub fn add_days(unix_ms: i64, days: i64) -> i64`

- Effects: `pure`

#### `pub fn add_months(unix_ms: i64, months: i64) -> i64`

The same day and time of another month, in UTC; the last day where the month is too short.

- Effects: `pure`

#### `pub fn parse_iso8601(text: str) -> Option<i64>`

Milliseconds since 1970 of a date such as `2024-02-29`, or of a time such as
`2024-02-29T13:34:56.789+01:00`. Seconds may be missing. Without a zone it is in UTC.

- Effects: `pure`

## std/tls

### Structs

#### `pub struct HttpsResponse`

TLS as the system brings it: Network.framework on macOS and iOS, OpenSSL on Linux, Schannel on Windows.
The connections are descriptors like those of `std/net`: `tcp_read_chunk`, `tcp_write_all`,
`tcp_shutdown` and `tcp_close` work on them, and so do the server and the pools of `std/http`.

Let the length of a message, not the end of the connection, say where it ends. On macOS and iOS the
system ends both directions at once, so `tcp_shutdown(fd, true)` gives up the answer, and it does not
tell a connection that someone cut from one that ended. Elsewhere reading gives an error after a cut.

- `ok: bool`
- `status: i64`
- `body: String`
- `error: String`

### Functions

#### `pub fn tls_connect(host: str, port: i32, roots_pem: str) -> Result<i32, String>`

Connects to a server and checks that its certificate is good and is for `host`. It has to come from
an authority that the system trusts, or from one in `roots_pem`, which is "" or more certificates. An
error says what is wrong. There is no way to go without the check: give the certificate of a server
that signs its own as `roots_pem`.

- Effects: `uses [Alloc, Net]`

#### `pub fn tls_listen(host: str, port: i32, cert_pem: str, key_pem: str) -> Result<i32, String>`

A listener for `tcp_accept`. `cert_pem` has the certificate of the server first, then those between it
and the authority. The handshake of a connection is part of its first read or write, which gives an
error if it fails; set a time limit before that with `Net.tcp_set_timeout_ms`.

- Effects: `uses [Alloc, Net]`

#### `pub fn https_listen(host: str, port: i32, cert_pem: str, key_pem: str, limits: HttpLimits) -> Result<HttpServer, String>`

A server for `http_serve` that speaks HTTP/2 or HTTP/1.1, as the client likes.

- Effects: `uses [Alloc, Net]`

#### `pub fn https_pool(host: str, port: i32, max: i64, roots_pem: str) -> ConnPool`

Connections for `http_pool_get` and `http_pool_send`; `conn_pool_close` ends them. For `roots_pem` see
`tls_connect`.

- Effects: `uses [Alloc, Net]`

#### `pub fn https_get(url: str) -> HttpsResponse`

One request over a connection of its own; `https_pool` keeps them open for more. It follows no
redirects.

- Effects: `uses [Alloc, Net]`

#### `pub fn https_post(url: str, content_type: str, body: str) -> HttpsResponse`

- Effects: `uses [Alloc, Net]`

#### `pub fn tls_is_https_url(url: str) -> bool`

- Effects: `pure`

## std/toml

### Structs

#### `pub struct TomlEntry`

- `section: String`
- `key: String`
- `kind: TomlKind`
- `str_val: String`
- `int_val: i64`
- `bool_val: bool`

#### `pub struct TomlDoc`

- `ok: bool`
- `error: String`
- `entries: Vec<TomlEntry>`

### Enums

#### `pub enum TomlKind`

- `TStr`
- `TInt`
- `TBool`

### Functions

#### `pub fn toml_parse(src: str) -> TomlDoc`

- Effects: `uses [Alloc]`

#### `pub fn toml_get_str(doc: TomlDoc, section: str, key: str) -> Option<String>`

- Effects: `uses [Alloc]`

#### `pub fn toml_get_int(doc: TomlDoc, section: str, key: str) -> Option<i64>`

- Effects: `pure`

#### `pub fn toml_get_bool(doc: TomlDoc, section: str, key: str) -> Option<bool>`

- Effects: `pure`

#### `pub fn toml_stringify(doc: TomlDoc) -> String`

- Effects: `uses [Alloc]`

## std/ui

### Structs

#### `pub struct App`

- `title: String`
- `width: i64`
- `height: i64`

#### `pub struct UiTester`

A window that nobody sees, for tests: its controls are real ones. Those of `ui_window` are too, and the
functions here look for a control in all of them.

#### `pub struct UiSize`

- `w: i64`
- `h: i64`

#### `pub struct Screen`

#### `pub struct View`

#### `pub struct Menu`

A menu of the window, and what is in it.

#### `pub struct MenuItem`

### Enums

#### `pub enum Control`

- `Text`
- `Button`
- `Field`
- `Checkbox`
- `Scroll`
- `Area`
- `Select`
- `Slider`
- `Progress`
- `Image`

#### `pub enum Prop`

- `Text`
- `Label`
- `Enabled`
- `Checked`
- `Style`
- `Tone`
- `Content`
- `Items`
- `Value`
- `Low`
- `High`
- `Focus`

#### `pub enum UiEvent`

- `Pressed`
- `TextChanged(String)`
- `Toggled(bool)`
- `Submitted`
- `Picked(i64)`
- `Scrolled(i64)`
- `Chosen(i64)`

#### `pub enum TextStyle`

- `Body`
- `Title`
- `Heading`
- `Caption`

#### `pub enum Tone`

What a colour means. The system chooses the colour itself, also for dark mode.

- `Normal`
- `Secondary`
- `Accent`
- `Danger`

#### `pub enum Align`

Where a child stands across the direction of its row or column.

- `Start`
- `Center`
- `End`
- `Fill`

### Functions

#### `pub fn ui_run(app: App, make: fn() -> View)`

Opens a window with what `make` gives, and comes back when a person closes it. `make` runs again
after everything that happens.

- Effects: `uses [Alloc, Ui]`

#### `pub fn ui_window(app: App, open: Signal<bool>, make: fn() -> View)`

Opens another window beside that of `ui_run`, from a handler or a task. It is there for as long as
`open` is true: this sets it, a person who closes the window clears it, and so can the program. After
everything that happens in one window, all of them show their state again. When the first window
closes, the others do too. It does nothing if `open` is true already.

- Effects: `uses [Alloc, Ui]`

#### `pub fn ui_spawn(f: fn())`

Runs `f` as a task: it can wait for the network or a time with `.await`, and the window goes on
meanwhile. What it changes shows when it waits again or ends. When the window closes, sleeping ends
at once, connections are closed and channels empty, and `ui_run` comes back when all tasks are done.

- Effects: `uses [Alloc, Ui]`

#### `pub fn ui_is_open() -> bool`

Whether the window is still open. A task that goes on for as long as the window asks this.

- Effects: `uses [Ui]`

#### `pub fn ui_alert(title: str, detail: str)`

Tells a person something in a window of its own.

- Effects: `uses [Alloc, Ui]`

#### `pub fn ui_confirm(title: str, detail: str, yes: str, no: str, on_yes: fn())`

Asks before something happens. `yes` and `no` are the words on the buttons.

- Effects: `uses [Alloc, Ui]`

#### `pub fn ui_open_file(title: str, on_path: fn(String))`

Lets a person choose a file. Nothing runs if they choose none.

- Effects: `uses [Alloc, Ui]`

#### `pub fn ui_save_file(title: str, name: str, on_path: fn(String))`

Lets a person choose where to write a file; `name` is what they start with. The system asks before
they choose one that exists.

- Effects: `uses [Alloc, Ui]`

#### `pub fn ui_copy(text: str)`

Puts text on the clipboard.

- Effects: `uses [Alloc, Ui]`

#### `pub fn ui_paste(on_text: fn(String))`

Gets the text on the clipboard, or "" if there is none.

- Effects: `uses [Alloc, Ui]`

#### `pub fn ui_test(app: App, make: fn() -> View) -> UiTester`

- Effects: `uses [Alloc, Ui]`

#### `pub fn UiTester.press(self, name: str)`

Uses the control with this text, label or key like a person: presses a button or checkbox.

- Effects: `uses [Alloc, Ui]`

#### `pub fn UiTester.type_text(self, name: str, text: str)`

Puts other text in a field.

- Effects: `uses [Alloc, Ui]`

#### `pub fn UiTester.submit(self, name: str)`

Presses Enter in a field.

- Effects: `uses [Alloc, Ui]`

#### `pub fn UiTester.pick(self, name: str, value: i64)`

Chooses the option or moves the slider.

- Effects: `uses [Alloc, Ui]`

#### `pub fn UiTester.choose(self, title: str)`

Chooses the first menu item with this title.

- Effects: `uses [Alloc, Ui]`

#### `pub fn UiTester.asked(self) -> String`

The title of the last question that has no answer yet, or "".

- Effects: `uses [Alloc, Ui]`

#### `pub fn UiTester.answer(self, is_yes: bool, path: str)`

Answers it. `path` is the file, for `ui_open_file` and `ui_save_file`.

- Effects: `uses [Alloc, Ui]`

#### `pub fn UiTester.wait_for(self, name: str)`

Lets the tasks run until a control has this text, label or key; it has five seconds for that.

- Effects: `uses [Alloc, Ui]`

#### `pub fn UiTester.scroll_to(self, name: str, top: i64)`

Scrolls so that `top` pixels of the inside are above what shows.

- Effects: `uses [Alloc, Ui]`

#### `pub fn UiTester.resize(self, width: i64, height: i64)`

- Effects: `uses [Alloc, Ui]`

#### `pub fn UiTester.close_window(self, name: str)`

Closes the window that this control is in, like a person. It is not for the first window.

- Effects: `uses [Alloc, Ui]`

#### `pub fn UiTester.has(self, name: str) -> bool`

Whether a control has this text, label or key.

- Effects: `uses [Alloc, Ui]`

#### `pub fn UiTester.text(self, name: str) -> String`

What the control shows.

- Effects: `uses [Alloc, Ui]`

#### `pub fn UiTester.is_enabled(self, name: str) -> bool`

- Effects: `uses [Alloc, Ui]`

#### `pub fn UiTester.is_checked(self, name: str) -> bool`

- Effects: `uses [Alloc, Ui]`

#### `pub fn UiTester.value(self, name: str) -> i64`

Which option is chosen, or where the slider is.

- Effects: `uses [Alloc, Ui]`

#### `pub fn UiTester.size(self, name: str, max_width: i64) -> UiSize`

The size that shows all of it, if it can be no wider than `max_width`.

- Effects: `uses [Alloc, Ui]`

#### `pub fn UiTester.count(self) -> i64`

How many controls the system has for all windows.

- Effects: `uses [Ui]`

#### `pub fn UiTester.close(self)`

- Effects: `uses [Alloc, Ui]`

#### `pub fn ui_render_html(v: View) -> String`

The view as HTML with its own style. A button with a key sends `POST /action/<key>`; `View.press`
runs what it does.

- Effects: `uses [Alloc]`

#### `pub fn ui_render_ansi(v: View) -> String`

The view as lines for a terminal.

- Effects: `uses [Alloc]`

#### `pub fn Screen.new(width: i64, height: i64) -> Screen`

- Effects: `pure`

#### `pub fn Screen.right_to_left(self) -> Screen`

For languages that are written from right to left: turns every row around.

- Effects: `uses [Alloc]`

#### `pub fn Screen<B: Backend>.show(inout self, wanted: View, inout system: B)`

Changes the controls to what `wanted` says, with as few calls as it takes.

- Effects: `uses [Alloc, Ui]`

#### `pub fn Screen<B: Backend>.resize(inout self, width: i64, height: i64, inout system: B)`

The window has another size.

- Effects: `uses [Alloc, Ui]`

#### `pub fn Screen<B: Backend>.scrolled(inout self, id: i64, top: i64, inout system: B)`

Somebody scrolled: makes the rows of a list that show now. The rest of the screen stays.

- Effects: `uses [Alloc, Ui]`

#### `pub fn Screen.event(inout self, id: i64, event: UiEvent) -> bool`

Runs what the program wants to happen. False if the control is gone, or nothing waits for this.

- Effects: `uses [Alloc, Ui]`

#### `pub fn Screen<B: Backend>.close(inout self, inout system: B)`

Takes everything off the screen.

- Effects: `uses [Alloc, Ui]`

#### `pub fn menu(title: str, items: Vec<MenuItem>) -> Menu`

- Effects: `uses [Alloc]`

#### `pub fn menu_item(title: str, on_choose: fn()) -> MenuItem`

- Effects: `uses [Alloc]`

#### `pub fn menu_line() -> MenuItem`

- Effects: `pure`

#### `pub fn MenuItem.shortcut(self, letter: str) -> MenuItem`

The letter that chooses it together with Command on macOS and with Control elsewhere. A capital
letter also needs Shift.

- Effects: `uses [Alloc]`

#### `pub fn MenuItem.enabled(self, is_on: bool) -> MenuItem`

- Effects: `uses [Alloc]`

#### `pub fn row(children: Vec<View>) -> View`

Children next to each other, in the middle of the height.

- Effects: `uses [Alloc]`

#### `pub fn column(children: Vec<View>) -> View`

Children below each other.

- Effects: `uses [Alloc]`

#### `pub fn stack(children: Vec<View>) -> View`

Children on top of each other, the last one in front.

- Effects: `uses [Alloc]`

#### `pub fn spacer() -> View`

Takes the room that is left in a row or column.

- Effects: `uses [Alloc]`

#### `pub fn scroll(child: View) -> View`

Shows a part of `child`, which can be higher than the room for it.

- Effects: `uses [Alloc]`

#### `pub fn list(count: i64, row_height: i64, row: fn(i64) -> View) -> View`

Rows below each other to scroll through, all of them `row_height` high. Only those that show exist, so
there can be very many: `row` makes the one with a number from 0. What a person has typed into a row
has to be in the state, since the row goes when it does not show.

- Effects: `uses [Alloc]`

#### `pub fn text(content: str) -> View`

- Effects: `uses [Alloc]`

#### `pub fn button(title: str, on_press: fn()) -> View`

- Effects: `uses [Alloc]`

#### `pub fn text_field(value: str, on_change: fn(String)) -> View`

One line of text to edit. It shows `value` again when `on_change` does not keep the new text.

- Effects: `uses [Alloc]`

#### `pub fn checkbox(title: str, is_checked: bool, on_change: fn(bool)) -> View`

- Effects: `uses [Alloc]`

#### `pub fn text_area(value: str, on_change: fn(String)) -> View`

Several lines of text to edit.

- Effects: `uses [Alloc]`

#### `pub fn select(options: Vec<String>, chosen: i64, on_change: fn(i64)) -> View`

One of `options`, by its number from 0; -1 if none is chosen.

- Effects: `uses [Alloc]`

#### `pub fn slider(value: i64, low: i64, high: i64, on_change: fn(i64)) -> View`

A number from `low` to `high`.

- Effects: `uses [Alloc]`

#### `pub fn progress(done: i64, total: i64) -> View`

How much of the work is done. With a `total` of 0 nobody knows.

- Effects: `uses [Alloc]`

#### `pub fn image(path: str, description: str) -> View`

The picture in the file `path`, a PNG or JPEG. `description` says what it shows, for people who do not see it.

- Effects: `uses [Alloc]`

#### `pub fn image_decorative(path: str) -> View`

A picture that says nothing; a screen reader skips it.

- Effects: `uses [Alloc]`

#### `pub fn View.menus(self, bar: Vec<Menu>) -> View`

The menus of the window. Only those of the outermost view count.

- Effects: `uses [Alloc]`

#### `pub fn View<K>.key(self, k: K) -> View`

Says which child of a list this is, so that it keeps its focus and text when the list changes.
Children of one parent need different keys.

- Effects: `uses [Alloc]`

#### `pub fn View.gap(self, px: i64) -> View`

The room between children.

- Effects: `uses [Alloc]`

#### `pub fn View.padding(self, px: i64) -> View`

The room on all four sides.

- Effects: `uses [Alloc]`

#### `pub fn View.grow(self, share: i64) -> View`

The share of the room that is left in the row or column around it. 0 means its own size.

- Effects: `uses [Alloc]`

#### `pub fn View.min_size(self, width: i64, height: i64) -> View`

- Effects: `uses [Alloc]`

#### `pub fn View.max_width(self, px: i64) -> View`

- Effects: `uses [Alloc]`

#### `pub fn View.align(self, across: Align) -> View`

- Effects: `uses [Alloc]`

#### `pub fn View.enabled(self, is_on: bool) -> View`

- Effects: `uses [Alloc]`

#### `pub fn View.style(self, style: TextStyle) -> View`

- Effects: `uses [Alloc]`

#### `pub fn View.tone(self, tone: Tone) -> View`

- Effects: `uses [Alloc]`

#### `pub fn View.label(self, spoken: str) -> View`

What a screen reader says for this.

- Effects: `uses [Alloc]`

#### `pub fn View.on_submit(self, f: fn()) -> View`

Runs when Enter is pressed in a text field.

- Effects: `uses [Alloc]`

#### `pub fn View.press(self, key: str) -> bool`

Presses the button with this key, for tests and servers. False if there is none that is enabled.

- Effects: `uses [Alloc]`

## std/uuid

### Functions

#### `pub fn uuid_v4_from_bytes(raw: Vec<u8>) -> String`

- Effects: `uses [Alloc]`

#### `pub fn uuid_v4() -> String`

- Effects: `uses [Alloc, Rand]`

#### `pub fn uuid_is_valid(s: str) -> bool`

- Effects: `pure`

#### `pub fn uuid_is_v4(s: str) -> bool`

- Effects: `pure`

