/**
 * @file Tree-sitter grammar for the Faro programming language
 * @license MIT
 */

/// <reference types="tree-sitter-cli/dsl" />
// @ts-check

const PREC = {
  CLOSURE: 1,
  ASSIGN: 2,
  OR: 3,
  AND: 4,
  COMPARE: 5,
  RANGE: 6,
  BITOR: 7,
  BITXOR: 8,
  BITAND: 9,
  SHIFT: 10,
  ADD: 11,
  MUL: 12,
  CAST: 13,
  UNARY: 14,
  POSTFIX: 15,
};

function commaSep(rule) {
  return optional(commaSep1(rule));
}

function commaSep1(rule) {
  return seq(rule, repeat(seq(',', rule)));
}

function commaSepTrailing(rule) {
  return optional(commaSep1Trailing(rule));
}

function commaSep1Trailing(rule) {
  return seq(rule, repeat(seq(',', rule)), optional(','));
}

function makeExprRules(suffix, exprFn, allowStruct) {
  const name = (base) => (suffix ? `_${base}${suffix}` : base);

  const binaryOps = [
    [PREC.OR, '||'],
    [PREC.AND, '&&'],
    [PREC.COMPARE, choice('==', '!=', '<', '<=', '>', '>=')],
    [PREC.RANGE, choice('..', '..=')],
    [PREC.BITOR, '|'],
    [PREC.BITXOR, '^'],
    [PREC.BITAND, '&'],
    [PREC.SHIFT, choice('<<', '>>')],
    [PREC.ADD, choice('+', '-')],
    [PREC.MUL, choice('*', '/', '%')],
  ];

  const rules = {
    [name('closure_expression')]: ($) =>
      prec.right(
        PREC.CLOSURE,
        seq(
          choice('||', seq('|', commaSepTrailing($.closure_parameter), '|')),
          optional(field('return_type', $.return_type)),
          field('body', exprFn($)),
        ),
      ),

    [name('assignment_expression')]: ($) =>
      prec.right(
        PREC.ASSIGN,
        seq(field('left', exprFn($)), '=', field('right', exprFn($))),
      ),

    [name('compound_assignment_expression')]: ($) =>
      prec.right(
        PREC.ASSIGN,
        seq(
          field('left', exprFn($)),
          field('operator', choice('+=', '-=', '*=', '/=', '%=')),
          field('right', exprFn($)),
        ),
      ),

    [name('binary_expression')]: ($) =>
      choice(
        ...binaryOps.map(([precedence, operator]) =>
          prec.left(
            precedence,
            seq(
              field('left', exprFn($)),
              field('operator', operator),
              field('right', exprFn($)),
            ),
          ),
        ),
      ),

    [name('cast_expression')]: ($) =>
      prec.left(
        PREC.CAST,
        seq(field('value', exprFn($)), 'as', field('type', $._type)),
      ),

    [name('unary_expression')]: ($) =>
      prec.right(
        PREC.UNARY,
        seq(
          field('operator', choice('-', '!')),
          field('argument', exprFn($)),
        ),
      ),

    [name('field_expression')]: ($) =>
      prec(
        PREC.POSTFIX,
        seq(
          field('value', exprFn($)),
          '.',
          field('field', choice($.identifier, $.tuple_index)),
        ),
      ),

    [name('await_expression')]: ($) =>
      prec(PREC.POSTFIX, seq(field('value', exprFn($)), '.', 'await')),

    [name('call_expression')]: ($) =>
      prec(
        PREC.POSTFIX,
        seq(field('function', exprFn($)), field('arguments', $.arguments)),
      ),

    [name('index_expression')]: ($) =>
      prec(
        PREC.POSTFIX,
        seq(field('value', exprFn($)), '[', field('index', $._expression), ']'),
      ),

    [name('try_expression')]: ($) =>
      prec(PREC.POSTFIX, seq(field('value', exprFn($)), '?')),
  };

  if (allowStruct) {
    rules._expression = ($) =>
      choice(
        $.closure_expression,
        $.assignment_expression,
        $.compound_assignment_expression,
        $.binary_expression,
        $.cast_expression,
        $.unary_expression,
        $.field_expression,
        $.await_expression,
        $.call_expression,
        $.index_expression,
        $.try_expression,
        $.struct_literal,
        $._primary_expression,
      );
  } else {
    rules._expression_no_struct = ($) =>
      choice(
        alias($._closure_expression_no_struct, $.closure_expression),
        alias($._assignment_expression_no_struct, $.assignment_expression),
        alias(
          $._compound_assignment_expression_no_struct,
          $.compound_assignment_expression,
        ),
        alias($._binary_expression_no_struct, $.binary_expression),
        alias($._cast_expression_no_struct, $.cast_expression),
        alias($._unary_expression_no_struct, $.unary_expression),
        alias($._field_expression_no_struct, $.field_expression),
        alias($._await_expression_no_struct, $.await_expression),
        alias($._call_expression_no_struct, $.call_expression),
        alias($._index_expression_no_struct, $.index_expression),
        alias($._try_expression_no_struct, $.try_expression),
        $._primary_expression,
      );
  }

  return rules;
}

module.exports = grammar({
  name: 'faro',

  extras: ($) => [/\s/, $.line_comment, $.block_comment],

  word: ($) => $.identifier,

  rules: {
    source_file: ($) => repeat(choice($._item, ';')),

    // -------------------------------------------------------------------------
    // Comments
    // -------------------------------------------------------------------------

    line_comment: (_) => token(seq('//', /[^\n]*/)),

    block_comment: (_) =>
      token(
        seq(
          '/*',
          repeat(
            choice(
              /[^/*]+/,
              /\/[^*]/,
              /\*+[^/*]/,
              seq(
                '/*',
                repeat(choice(/[^/*]+/, /\/[^*]/, /\*+[^/*]/)),
                /\*+\//,
              ),
            ),
          ),
          /\*+\//,
        ),
      ),

    // -------------------------------------------------------------------------
    // Top-level Items & Attributes
    // -------------------------------------------------------------------------

    _item: ($) =>
      choice(
        $.attribute_item,
        $.module_declaration,
        $.use_declaration,
        $.import_declaration,
        $.function_item,
        $.struct_item,
        $.enum_item,
        $.trait_item,
        $.impl_item,
        $.cap_item,
        $.type_item,
        $.const_item,
        $.static_item,
        $.extern_block,
        $.comptime_item,
      ),

    attribute_item: ($) =>
      seq(
        '@',
        field('name', $.identifier),
        optional(field('arguments', $.attribute_arguments)),
      ),

    attribute_arguments: ($) =>
      seq('(', commaSepTrailing($.attribute_argument), ')'),

    attribute_argument: ($) =>
      choice(
        $.identifier,
        $.integer_literal,
        $.float_literal,
        $.string_literal,
        $.char_literal,
        $.boolean_literal,
      ),

    visibility_modifier: (_) => 'pub',

    struct_modifier: (_) => choice('unique', 'view'),

    mutable_specifier: (_) => 'mut',

    parameter_modifier: (_) => choice('inout', 'take', 'mut'),

    module_declaration: ($) =>
      seq(
        optional($.visibility_modifier),
        choice('module', 'mod'),
        field('name', $._module_path),
        optional(field('body', $.declaration_list)),
      ),

    _module_path: ($) =>
      choice($.identifier, alias($.scoped_module_path, $.scoped_identifier)),

    scoped_module_path: ($) =>
      seq(field('path', $._module_path), '.', field('name', $.identifier)),

    use_declaration: ($) =>
      seq(optional($.visibility_modifier), 'use', field('argument', $._use_tree)),

    import_declaration: ($) =>
      seq(
        optional($.visibility_modifier),
        'import',
        field('argument', choice($.string_literal, $._use_tree)),
      ),

    _use_tree: ($) =>
      choice(
        $.identifier,
        $.scoped_identifier,
        $.scoped_use_list,
        $.use_list,
      ),

    _path: ($) => choice($.identifier, $.scoped_identifier),

    scoped_identifier: ($) =>
      seq(field('path', $._path), '.', field('name', $.identifier)),

    scoped_use_list: ($) =>
      seq(field('path', $._path), '.', field('list', $.use_list)),

    use_list: ($) => seq('{', commaSepTrailing($._use_tree), '}'),

    function_item: ($) =>
      seq(
        optional($.visibility_modifier),
        'fn',
        field('name', $.identifier),
        optional(field('type_parameters', $.type_parameters)),
        field('parameters', $.parameters),
        optional(field('return_type', $.return_type)),
        optional(field('uses', $.uses_clause)),
        optional(field('contract', $.contract_clause)),
        field('body', $.block),
      ),

    function_signature_item: ($) =>
      seq(
        optional($.visibility_modifier),
        'fn',
        field('name', $.identifier),
        optional(field('type_parameters', $.type_parameters)),
        field('parameters', $.parameters),
        optional(field('return_type', $.return_type)),
        optional(field('uses', $.uses_clause)),
      ),

    type_parameters: ($) =>
      seq('<', commaSep1Trailing($.type_parameter), '>'),

    type_parameter: ($) =>
      choice(
        seq('cap', field('name', $.identifier)),
        seq('const', field('name', $.identifier), ':', field('type', $._type)),
        seq(
          field('name', $.identifier),
          optional(field('bounds', $.trait_bounds)),
        ),
      ),

    trait_bounds: ($) => seq(':', $._named_type, repeat(seq('+', $._named_type))),

    parameters: ($) => seq('(', commaSepTrailing($.parameter), ')'),

    parameter: ($) =>
      choice(
        seq(optional($.parameter_modifier), $.self),
        seq(
          optional($.parameter_modifier),
          field('pattern', $.identifier),
          ':',
          field('type', $._type),
        ),
      ),

    return_type: ($) =>
      seq(
        '->',
        field('type', $._non_fn_type),
        optional(field('error', $.error_set)),
      ),

    error_set: ($) => seq('!', $._type_path, repeat(seq('|', $._type_path))),

    uses_clause: ($) =>
      seq(
        'uses',
        choice(seq('[', commaSepTrailing($._type_path), ']'), $._type_path),
      ),

    contract_clause: ($) =>
      seq(
        'contract',
        '{',
        repeat(choice(seq($.contract_item, optional(';')), ';')),
        '}',
      ),

    contract_item: ($) =>
      seq(
        field(
          'kind',
          choice('require', 'ensure', 'invariant', 'decreases', 'onfail'),
        ),
        field('condition', $._expression),
      ),

    struct_item: ($) =>
      seq(
        optional($.visibility_modifier),
        optional(field('modifier', $.struct_modifier)),
        'struct',
        field('name', $.identifier),
        optional(field('type_parameters', $.type_parameters)),
        field('body', $.field_declaration_list),
      ),

    field_declaration_list: ($) =>
      seq(
        '{',
        repeat(
          choice(
            seq(
              choice($.field_declaration, $.invariant_clause),
              optional(choice(',', ';')),
            ),
            ',',
            ';',
          ),
        ),
        '}',
      ),

    field_declaration: ($) =>
      seq(
        optional($.visibility_modifier),
        field('name', $.identifier),
        ':',
        field('type', $._type),
      ),

    invariant_clause: ($) => seq('invariant', field('condition', $._expression)),

    enum_item: ($) =>
      seq(
        optional($.visibility_modifier),
        'enum',
        field('name', $.identifier),
        optional(field('type_parameters', $.type_parameters)),
        field('body', $.enum_variant_list),
      ),

    enum_variant_list: ($) =>
      seq(
        '{',
        repeat(choice(seq($.enum_variant, optional(choice(',', ';'))), ',', ';')),
        '}',
      ),

    enum_variant: ($) =>
      seq(
        field('name', $.identifier),
        optional(field('fields', $.enum_variant_fields)),
      ),

    enum_variant_fields: ($) => seq('(', commaSepTrailing($._type), ')'),

    trait_item: ($) =>
      seq(
        optional($.visibility_modifier),
        'trait',
        field('name', $.identifier),
        optional(field('type_parameters', $.type_parameters)),
        field('body', $.trait_body),
      ),

    trait_body: ($) =>
      seq('{', repeat(choice(seq(choice($.function_signature_item, $.function_item, $.associated_type), optional(';')), ';')), '}'),

    associated_type: ($) =>
      seq('type', field('name', $.identifier), optional(field('bounds', $.trait_bounds))),

    impl_item: ($) =>
      seq(
        optional($.visibility_modifier),
        'impl',
        optional(field('type_parameters', $.type_parameters)),
        choice(
          seq(field('trait', $._named_type), 'for', field('type', $._type)),
          field('type', $._named_type),
        ),
        optional(field('uses', $.uses_clause)),
        field('body', $.declaration_list),
      ),

    declaration_list: ($) => seq('{', repeat(choice($._item, ';')), '}'),

    cap_item: ($) =>
      seq(
        optional($.visibility_modifier),
        'cap',
        field('name', $.identifier),
        choice(
          seq('=', '[', commaSepTrailing($._type_path), ']'),
          field('body', $.trait_body),
        ),
      ),

    type_item: ($) =>
      seq(
        optional($.visibility_modifier),
        'type',
        field('name', $.identifier),
        optional(field('type_parameters', $.type_parameters)),
        '=',
        field('type', $._type),
      ),

    const_item: ($) =>
      seq(
        optional($.visibility_modifier),
        'const',
        field('name', $.identifier),
        ':',
        field('type', $._type),
        '=',
        field('value', $._expression),
      ),

    static_item: ($) =>
      seq(
        optional($.visibility_modifier),
        'static',
        optional($.mutable_specifier),
        field('name', $.identifier),
        ':',
        field('type', $._type),
        '=',
        field('value', $._expression),
      ),

    extern_block: ($) =>
      seq(
        optional($.visibility_modifier),
        'extern',
        field('abi', $.string_literal),
        field('body', $.trait_body),
      ),

    comptime_item: ($) => seq('comptime', field('body', $.block)),

    // -------------------------------------------------------------------------
    // Types
    // -------------------------------------------------------------------------

    _type: ($) => choice($.function_type, $._non_fn_type),

    _non_fn_type: ($) =>
      choice(
        $.static_type,
        $.unit_type,
        $.parenthesized_type,
        $.tuple_type,
        $.array_type,
        $._named_type,
      ),

    function_type: ($) =>
      seq(
        'fn',
        '(',
        commaSepTrailing($.function_type_parameter),
        ')',
        optional(field('return_type', $.return_type)),
        optional(field('uses', $.uses_clause)),
      ),

    function_type_parameter: ($) =>
      seq(optional($.parameter_modifier), $._type),

    static_type: ($) => seq('static', field('type', $._named_type)),

    unit_type: (_) => seq('(', ')'),

    parenthesized_type: ($) => seq('(', $._type, ')'),

    tuple_type: ($) => seq('(', $._type, ',', commaSepTrailing($._type), ')'),

    array_type: ($) =>
      seq(
        '[',
        field('element', $._type),
        ';',
        field('length', $._expression),
        ']',
      ),

    _named_type: ($) => choice($._type_path, $.generic_type),

    _type_path: ($) =>
      choice(alias($.identifier, $.type_identifier), $.scoped_type_identifier),

    scoped_type_identifier: ($) =>
      seq(
        field('path', $._type_path),
        '.',
        field('name', alias($.identifier, $.type_identifier)),
      ),

    generic_type: ($) =>
      seq(field('type', $._type_path), field('type_arguments', $.type_arguments)),

    type_arguments: ($) => seq('<', commaSep1Trailing(choice($._type, $.integer_literal)), '>'),

    // -------------------------------------------------------------------------
    // Statements & Blocks
    // -------------------------------------------------------------------------

    block: ($) => seq('{', repeat(choice($._statement, ';')), '}'),

    _statement: ($) =>
      choice(
        $.let_declaration,
        $.return_statement,
        $.fail_statement,
        $.break_statement,
        $.continue_statement,
        $.defer_statement,
        $.while_statement,
        $.for_statement,
        $.loop_statement,
        $.with_statement,
        $.function_item,
        $.expression_statement,
      ),

    let_declaration: ($) =>
      seq(
        'let',
        optional($.mutable_specifier),
        field('pattern', $._pattern),
        optional(seq(':', field('type', $._type))),
        '=',
        field('value', $._expression),
      ),

    return_statement: ($) =>
      prec.right(seq('return', optional(field('value', $._expression)))),

    fail_statement: ($) => seq('fail', field('value', $._expression)),

    break_statement: ($) =>
      prec.right(seq('break', optional(field('label', $.loop_label)))),

    continue_statement: ($) =>
      prec.right(seq('continue', optional(field('label', $.loop_label)))),

    loop_label: ($) => seq('@', $.identifier),

    // `t.0`, and `t.0.1` for a tuple in a tuple.
    tuple_index: (_) => token.immediate(/[0-9]+(\.[0-9]+)?/),

    defer_statement: ($) => seq('defer', $._statement),

    while_statement: ($) =>
      seq(
        optional(field('label', $.loop_label)),
        'while',
        field('condition', $._expression_no_struct),
        repeat($.loop_clause),
        field('body', $.block),
      ),

    loop_clause: ($) =>
      seq(
        field('kind', choice('invariant', 'decreases')),
        field('condition', $._expression_no_struct),
      ),

    for_statement: ($) =>
      seq(
        optional(field('label', $.loop_label)),
        'for',
        optional('inout'),
        field('pattern', $._pattern),
        'in',
        field('value', $._expression_no_struct),
        field('body', $.block),
      ),

    loop_statement: ($) => seq('loop', field('body', $.block)),

    with_statement: ($) =>
      seq(
        'with',
        '{',
        repeat(
          choice(
            seq($.capability_binding, optional(choice(',', ';'))),
            ',',
            ';',
          ),
        ),
        '}',
        field('body', $.block),
      ),

    capability_binding: ($) =>
      seq(
        field('capability', $.identifier),
        ':',
        optional('inout'),
        field('value', $._expression),
      ),

    expression_statement: ($) => $._expression,

    // -------------------------------------------------------------------------
    // Expressions
    // -------------------------------------------------------------------------

    ...makeExprRules('', ($) => $._expression, true),
    ...makeExprRules('_no_struct', ($) => $._expression_no_struct, false),

    closure_parameter: ($) =>
      seq(
        optional($.parameter_modifier),
        field('pattern', $.identifier),
        optional(seq(':', field('type', $._type))),
      ),

    arguments: ($) => seq('(', commaSepTrailing($._argument), ')'),

    _argument: ($) => choice($.named_argument, $.inout_argument, $.rest_argument, $._expression),

    named_argument: ($) =>
      seq(
        field('name', $.identifier),
        ':',
        optional('inout'),
        field('value', $._expression),
      ),

    inout_argument: ($) => seq('inout', $._expression),

    // `P(..p, x: 3)`: the fields that are left come from `p`.
    rest_argument: ($) => seq('..', $._expression),

    struct_literal: ($) =>
      seq(
        field('name', choice($.identifier, $.field_expression)),
        '{',
        optional($.field_initializer_list),
        '}',
      ),

    field_initializer_list: ($) =>
      seq(
        $.field_initializer,
        repeat(seq(choice(',', ';'), $.field_initializer)),
        optional(choice(',', ';')),
      ),

    field_initializer: ($) =>
      seq(field('name', $.identifier), ':', field('value', $._expression)),

    _primary_expression: ($) =>
      choice(
        $.identifier,
        $.self,
        $.integer_literal,
        $.float_literal,
        $.string_literal,
        $.char_literal,
        $.boolean_literal,
        $.unit_expression,
        $.parenthesized_expression,
        $.tuple_expression,
        $.array_expression,
        $.if_expression,
        $.match_expression,
        $.unsafe_block,
        $.comptime_block,
        $.block,
      ),

    unit_expression: (_) => seq('(', ')'),

    parenthesized_expression: ($) => seq('(', $._expression, ')'),

    tuple_expression: ($) =>
      seq('(', $._expression, ',', commaSepTrailing($._expression), ')'),

    array_expression: ($) =>
      seq(
        '[',
        optional(
          choice(
            seq($._expression, ';', $._expression),
            commaSep1Trailing($._expression),
          ),
        ),
        ']',
      ),

    if_expression: ($) =>
      prec.right(
        seq(
          'if',
          field('condition', $._expression_no_struct),
          field('consequence', $.block),
          optional(field('alternative', $.else_clause)),
        ),
      ),

    else_clause: ($) => seq('else', choice($.block, $.if_expression)),

    match_expression: ($) =>
      seq(
        'match',
        field('value', $._expression_no_struct),
        field('body', $.match_block),
      ),

    match_block: ($) =>
      seq(
        '{',
        repeat(choice(seq($.match_arm, optional(choice(',', ';'))), ',', ';')),
        '}',
      ),

    match_arm: ($) =>
      seq(
        field('pattern', $._pattern),
        optional(seq('if', field('guard', $._expression))),
        '=>',
        field(
          'value',
          choice(
            $.fail_statement,
            $.return_statement,
            $.break_statement,
            $.continue_statement,
            $._expression,
          ),
        ),
      ),

    unsafe_block: ($) => seq('unsafe', field('body', $.block)),

    comptime_block: ($) => seq('comptime', field('body', $.block)),

    // -------------------------------------------------------------------------
    // Patterns
    // -------------------------------------------------------------------------

    _pattern: ($) => choice($._pattern_side, $.or_pattern),

    or_pattern: ($) => prec.left(seq($._pattern, '|', $._pattern_side)),

    _pattern_side: ($) =>
      choice(
        $.range_pattern,
        $.wildcard_pattern,
        $._pattern_path,
        $.tuple_struct_pattern,
        $.tuple_pattern,
        $.negative_literal,
        $.integer_literal,
        $.float_literal,
        $.string_literal,
        $.char_literal,
        $.boolean_literal,
      ),

    wildcard_pattern: (_) => '_',

    range_pattern: ($) =>
      seq(
        choice($.integer_literal, $.negative_literal, $.char_literal),
        choice('..', '..='),
        choice($.integer_literal, $.negative_literal, $.char_literal),
      ),

    field_pattern: ($) =>
      seq(field('name', $.identifier), ':', field('pattern', $._pattern)),

    rest_pattern: (_) => '..',

    _pattern_path: ($) =>
      choice($.identifier, alias($.scoped_pattern_path, $.scoped_identifier)),

    scoped_pattern_path: ($) =>
      seq(field('path', $._pattern_path), '.', field('name', $.identifier)),

    tuple_struct_pattern: ($) =>
      seq(
        field('type', $._pattern_path),
        '(',
        commaSepTrailing(choice($._pattern, $.field_pattern, $.rest_pattern)),
        ')',
      ),

    tuple_pattern: ($) => seq('(', commaSepTrailing($._pattern), ')'),

    negative_literal: ($) =>
      seq('-', choice($.integer_literal, $.float_literal)),

    // -------------------------------------------------------------------------
    // Lexical Tokens
    // -------------------------------------------------------------------------

    self: (_) => 'self',

    boolean_literal: (_) => choice('true', 'false'),

    integer_literal: (_) =>
      token(
        choice(
          /0[xX][0-9a-fA-F_]+/,
          /0[bB][01_]+/,
          /0[oO][0-7_]+/,
          /[0-9][0-9_]*/,
        ),
      ),

    float_literal: (_) =>
      token(/[0-9][0-9_]*\.[0-9][0-9_]*([eE][+-]?[0-9_]+)?/),

    string_literal: ($) =>
      choice(
        seq(
          '"""',
          repeat(choice(token.immediate(prec(1, /[^"\\]+/)), token.immediate(/"{1,2}[^"]/ ), $.escape_sequence)),
          token.immediate('"""'),
        ),
        seq(
          'r"""',
          repeat(choice(token.immediate(prec(1, /[^"]+/)), token.immediate(/"{1,2}[^"]/))),
          token.immediate('"""'),
        ),
        seq('r#"', repeat(token.immediate(prec(1, /([^"]|"[^#])+/))), token.immediate('"#')),
        seq('r"', repeat(token.immediate(prec(1, /[^"\n]+/))), token.immediate('"')),
        seq(
          'f"""',
          repeat(
            choice(
              token.immediate(prec(1, /[^"\\{}]+/)),
              token.immediate(/"{1,2}[^"]/),
              token.immediate('{{'),
              token.immediate('}}'),
              $.escape_sequence,
              seq('{', $.expression, '}'),
            ),
          ),
          token.immediate('"""'),
        ),
        seq(
          'f"',
          repeat(
            choice(
              token.immediate(prec(1, /[^"\\\n{}]+/)),
              token.immediate('{{'),
              token.immediate('}}'),
              $.escape_sequence,
              seq('{', $.expression, '}'),
            ),
          ),
          token.immediate('"'),
        ),
        seq(
          '"',
          repeat(
            choice(
              token.immediate(prec(1, /[^"\\\n]+/)),
              $.escape_sequence,
            ),
          ),
          token.immediate('"'),
        ),
      ),

    char_literal: ($) =>
      seq(
        "'",
        choice(token.immediate(prec(1, /[^'\\\n]/)), $.escape_sequence),
        token.immediate("'"),
      ),

    escape_sequence: (_) =>
      token.immediate(
        seq(
          '\\',
          choice(
            /[nrt\\"0']/,
            /x[0-9a-fA-F]{2}/,
            /u\{[0-9a-fA-F]+\}/,
            /./,
          ),
        ),
      ),

    identifier: (_) => /[A-Za-z_][A-Za-z0-9_]*/,
  },
});
