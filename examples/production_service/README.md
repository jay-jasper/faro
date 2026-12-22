# Faro Full-Stack Production Service Example

A full-stack commercial backend microservice written in 100% pure Faro (`v1.0.0`), combining:

- **HTTP/1.1 + CORS routing** (`std/net`, `std/http`)
- **UUIDv4 user IDs** (`std/uuid`)
- **PBKDF2-HMAC-SHA256 password hashing** (`std/crypto`)
- **HS256 JWT authentication** (`std/jwt`)
- **Embedded WAL-backed document persistence** (`std/db`, `std/kv`, `std/fs`)
- **ISO-8601 timestamps & structured JSON logging** (`std/time`, `std/log`)
- **Tier 3 Z3-verified ledger contract** (`ledger_apply_delta`)
- **Graceful `SIGINT`/`SIGTERM` shutdown** (`Process.install_sigint_handler()` / `Process.should_exit()`)

## Endpoints

- `GET /health` -> `200 application/json` `{"status":"ok","version":"1.0.0","time":"<ISO-8601>"}`
- `POST /users` (`{"username":"...","password":"..."}`) -> `201 application/json` `{"id":"<uuid-v4>","token":"<jwt>"}`
- `GET /me` (`Authorization: Bearer <jwt>`) -> `200 application/json` verified JWT payload (`401` `{"error":"unauthorized"}` otherwise)
- Any other path -> `404 application/json` `{"error":"not_found"}`

## Verify, Test & Run

```sh
# Verify Z3 contract on ledger_apply_delta
faroc verify examples/production_service

# Run end-to-end tests with Perceus leak checking (0 leaks)
faroc test examples/production_service

# Run the production service on 127.0.0.1:8080
faroc run examples/production_service
```

From the repository root with the bootstrapped compiler:

```sh
./build/faroc verify examples/production_service
./build/faroc test --rt runtime -o build/test_production_service examples/production_service
./build/faroc build --rt runtime -o build/production_service examples/production_service
./build/production_service --help
```
