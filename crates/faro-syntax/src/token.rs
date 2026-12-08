use faro_diag::Span;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TokenKind {
    // 41 Reserved Keywords
    KwMod,
    KwPub,
    KwUse,
    KwFn,
    KwStruct,
    KwEnum,
    KwTrait,
    KwImpl,
    KwType,
    KwConst,
    KwStatic,
    KwExtern,
    KwCap,
    KwLet,
    KwMut,
    KwSelf,
    KwInout,
    KwTake,
    KwUnique,
    KwView,
    KwUnsafe,
    KwIf,
    KwElse,
    KwMatch,
    KwFor,
    KwIn,
    KwWhile,
    KwReturn,
    KwBreak,
    KwContinue,
    KwFail,
    KwAwait,
    KwUses,
    KwWith,
    KwContract,
    KwRequire,
    KwEnsure,
    KwOnfail,
    KwInvariant,
    KwDecreases,
    KwComptime,

    // Boolean literals (not counted in 41 keywords)
    KwTrue,
    KwFalse,

    // Identifiers & Literals
    Ident,
    IntLit,
    FloatLit,
    StringLit,
    CharLit,

    // Delimiters & Separators
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Comma,
    Colon,
    Semi,
    Dot,
    DotDot,
    Arrow,
    FatArrow,
    At,
    Question,

    // Operators
    Eq,
    EqEq,
    BangEq,
    Lt,
    LtEq,
    Gt,
    GtEq,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Bang,
    Amp,
    AmpAmp,
    Pipe,
    PipePipe,
    Caret,
    Shl,
    Shr,

    // Rustism helper tokens (never valid Faro syntax; trigger E_RUSTISM_* in parser)
    ColonColon,
    Lifetime,

    Eof,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
    pub lexeme: String,
    pub is_virtual_semi: bool,
}

pub fn keyword_from_str(s: &str) -> Option<TokenKind> {
    use TokenKind::*;
    Some(match s {
        "mod" => KwMod,
        "pub" => KwPub,
        "use" => KwUse,
        "fn" => KwFn,
        "struct" => KwStruct,
        "enum" => KwEnum,
        "trait" => KwTrait,
        "impl" => KwImpl,
        "type" => KwType,
        "const" => KwConst,
        "static" => KwStatic,
        "extern" => KwExtern,
        "cap" => KwCap,
        "let" => KwLet,
        "mut" => KwMut,
        "self" => KwSelf,
        "inout" => KwInout,
        "take" => KwTake,
        "unique" => KwUnique,
        "view" => KwView,
        "unsafe" => KwUnsafe,
        "if" => KwIf,
        "else" => KwElse,
        "match" => KwMatch,
        "for" => KwFor,
        "in" => KwIn,
        "while" => KwWhile,
        "return" => KwReturn,
        "break" => KwBreak,
        "continue" => KwContinue,
        "fail" => KwFail,
        "await" => KwAwait,
        "uses" => KwUses,
        "with" => KwWith,
        "contract" => KwContract,
        "require" => KwRequire,
        "ensure" => KwEnsure,
        "onfail" => KwOnfail,
        "invariant" => KwInvariant,
        "decreases" => KwDecreases,
        "comptime" => KwComptime,
        "true" => KwTrue,
        "false" => KwFalse,
        _ => return None,
    })
}

impl TokenKind {
    pub fn can_end_stmt(self) -> bool {
        use TokenKind::*;
        matches!(
            self,
            Ident
                | IntLit
                | FloatLit
                | StringLit
                | CharLit
                | KwTrue
                | KwFalse
                | KwSelf
                | RParen
                | RBracket
                | RBrace
                | Question
                | KwBreak
                | KwContinue
                | KwReturn
                | KwAwait
                | Gt
        )
    }

    pub fn suppresses_virtual_semi(self) -> bool {
        use TokenKind::*;
        matches!(
            self,
            KwElse
                | KwContract
                | KwUses
                | KwInvariant
                | KwDecreases
                | LBrace
                | Dot
                | Semi
                | Eof
        )
    }
}
