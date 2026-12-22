# Faro JSON REST API Microservice Example

A commercial JSON REST API microservice written in pure Faro, dogfooding `std/net`, `std/http`, `std/crypto`, `std/time`, `std/log`, and structured OS-thread concurrency (`Task.scope_begin` / `Task.spawn_parallel` / `Task.scope_end`).

## Endpoints

- `GET /health` -> `200 application/json` `{"status":"ok","timestamp":"<iso8601>"}`
- `GET /users/:id?role=<role>` -> `200 application/json` `{"id":"<id>","role":"<role_or_guest>"}`
- `GET /hash?q=<input>` -> `200 application/json` `{"sha256":"<hex>"}` (`400` if `q` is missing)
- Any other path -> `404 application/json` `{"error":"not_found"}`

## Test & Run

```sh
# Run unit + live multi-threaded loopback HTTP integration tests (0 leaks verified)
faroc test examples/api_server

# Run the server on 127.0.0.1:8080
faroc run examples/api_server
```

From the repository root with the bootstrapped compiler:

```sh
./build/faroc test --rt runtime -o build/test_api_server examples/api_server
./build/faroc build --rt runtime -o build/api_server examples/api_server
./build/api_server --help
```
