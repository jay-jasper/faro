; Gutter Play button next to `fn main()`
(
  (function_item
    name: (identifier) @run
    (#eq? @run "main"))
  (#set! tag faro-run)
)

; Gutter Play button next to `fn test_*()`
(
  (function_item
    name: (identifier) @run
    (#match? @run "^test_"))
  (#set! tag faro-test)
)
