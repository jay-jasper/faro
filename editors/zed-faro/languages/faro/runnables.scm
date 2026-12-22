; Gutter Play button next to `fn main(...)` (with or without `uses [...]`)
(
  (_
    "fn"
    .
    (identifier) @run)
  (#eq? @run "main")
  (#set! tag faro-run)
)

; Gutter Play button next to `fn test_*(...)` (with or without `uses [...]`)
(
  (_
    "fn"
    .
    (identifier) @run)
  (#match? @run "^test_")
  (#set! tag faro-test)
)
