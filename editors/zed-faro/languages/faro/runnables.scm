; Gutter Play button on `main` (works with or without `uses [...]` / `contract`)
(
  ((identifier) @run
    (#eq? @run "main")) @_faro-run
  (#set! tag faro-run)
)

; Gutter Play button on `test_*` functions (works with or without `uses [...]`)
(
  ((identifier) @run
    (#match? @run "^test_")) @_faro-test
  (#set! tag faro-test)
)
