; Gutter Play button on `fn main` (works with or without `uses [...]` / `contract`)
(
  (function_item
    name: (identifier) @run
    (#eq? @run "main")) @_faro-run
  (#set! tag faro-run)
)

; Gutter Play button on `@test` functions
(
  (attribute_item
    name: (identifier) @_attr
    (#eq? @_attr "test"))
  .
  (function_item
    name: (identifier) @run) @_faro-test
  (#set! tag faro-test)
)

; Gutter Play button on `fn test_*` functions (works with or without `uses [...]`)
(
  (function_item
    name: (identifier) @run
    (#match? @run "^test_")) @_faro-test
  (#set! tag faro-test)
)
