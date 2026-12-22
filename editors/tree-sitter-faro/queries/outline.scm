(function_item
  "fn" @context
  name: (identifier) @name) @item

(struct_item
  "struct" @context
  name: (identifier) @name) @item

(enum_item
  "enum" @context
  name: (identifier) @name) @item

(trait_item
  "trait" @context
  name: (identifier) @name) @item

(impl_item
  "impl" @context
  type: (_) @name) @item

(cap_item
  "cap" @context
  name: (identifier) @name) @item
