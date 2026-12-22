# Faro CSV Data-Processing CLI Example

A commercial CSV filtering and aggregation CLI written in pure Faro, dogfooding `std/csv`, `std/fs`, and `std/cli`.

## Features

- Parses RFC 4180-style CSV tables (including quoted commas, escaped quotes `""`, and CRLF/LF line endings) via `csv_parse_table`.
- Optional column equality filtering (`--filter-col <idx>`, `--filter-val <str>`) and integer column aggregation (`--sum-col <idx>`), emitting JSON summary `{total_rows, matched_rows, sum_val, min_val, max_val}`.
- Verified with zero memory leaks (`faro_rt_live_allocs() == 0`).

## Test & Run

```sh
# Run CSV summarization and file-pipeline tests
faroc test examples/csv_cli

# Build and run the CLI binary
./build/faroc build --rt runtime -o build/csv_cli examples/csv_cli
./build/csv_cli --file data.csv --filter-col 1 --filter-val eng --sum-col 2
```
