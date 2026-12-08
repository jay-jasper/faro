use crate::ast::*;
use crate::rustisms;
use crate::token::{Token, TokenKind};
use faro_diag::{Diagnostic, Span};

pub fn parse_tokens(file_name: &str, tokens: Vec<Token>) -> (File, Vec<Diagnostic>) {
    let mut p = Parser::new(file_name, tokens);
    let file = p.parse_file();
    (file, p.diagnostics)
}

struct Parser {
    file_name: String,
    tokens: Vec<Token>,
    pos: usize,
    diagnostics: Vec<Diagnostic>,
    /// True outside `if`/`while`/`for`/`match` headers so `Ident { field: val }` triggers E_RUSTISM_BRACE_STRUCT
    allow_brace_struct_hint: bool,
}

impl Parser {
    fn new(file_name: &str, mut tokens: Vec<Token>) -> Self {
        if tokens.last().map(|t| t.kind) != Some(TokenKind::Eof) {
            let end = tokens.last().map(|t| t.span.end).unwrap_or(0);
            tokens.push(Token {
                kind: TokenKind::Eof,
                span: Span::new(file_name, end, end),
                lexeme: String::new(),
                is_virtual_semi: false,
            });
        }
        Self {
            file_name: file_name.to_string(),
            tokens,
            pos: 0,
            diagnostics: Vec::new(),
            allow_brace_struct_hint: true,
        }
    }

    fn cur(&self) -> &Token {
        self.tokens
            .get(self.pos)
            .unwrap_or_else(|| self.tokens.last().expect("EOF token"))
    }

    fn peek(&self, offset: usize) -> &Token {
        self.tokens
            .get(self.pos + offset)
            .unwrap_or_else(|| self.tokens.last().expect("EOF token"))
    }

    fn kind(&self) -> TokenKind {
        self.cur().kind
    }

    fn at(&self, k: TokenKind) -> bool {
        self.kind() == k
    }

    fn bump(&mut self) -> Token {
        let tok = self.cur().clone();
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        tok
    }

    fn eat(&mut self, k: TokenKind) -> Option<Token> {
        if self.at(k) {
            Some(self.bump())
        } else {
            None
        }
    }

    fn skip_semis(&mut self) {
        while self.at(TokenKind::Semi) {
            self.bump();
        }
    }

    fn skip_struct_seps(&mut self) {
        while self.at(TokenKind::Comma) || self.at(TokenKind::Semi) {
            self.bump();
        }
    }

    fn error_here(&mut self, msg: impl Into<String>) {
        let sp = self.cur().span.clone();
        self.diagnostics
            .push(Diagnostic::error("E_SYNTAX", sp, msg));
    }

    fn expect(&mut self, k: TokenKind, label: &str) -> Token {
        if self.at(k) {
            self.bump()
        } else {
            let cur = self.cur().clone();
            self.diagnostics.push(Diagnostic::error(
                "E_SYNTAX",
                cur.span.clone(),
                format!("Expected {label}, found {:?} ({:?}).", cur.kind, cur.lexeme),
            ));
            cur
        }
    }

    /// Split `>>` into two `>` tokens when closing nested generic type parameter/argument lists.
    fn expect_gt(&mut self) -> Token {
        if self.at(TokenKind::Shr) {
            let cur = self.cur().clone();
            let first = Token {
                kind: TokenKind::Gt,
                span: Span::new(&self.file_name, cur.span.start, cur.span.start + 1),
                lexeme: ">".into(),
                is_virtual_semi: false,
            };
            let second = Token {
                kind: TokenKind::Gt,
                span: Span::new(&self.file_name, cur.span.start + 1, cur.span.end),
                lexeme: ">".into(),
                is_virtual_semi: false,
            };
            self.tokens[self.pos] = first;
            self.tokens.insert(self.pos + 1, second);
        }
        self.expect(TokenKind::Gt, "`>`")
    }

    fn at_gt_or_shr(&self) -> bool {
        self.at(TokenKind::Gt) || self.at(TokenKind::Shr)
    }

    fn expect_ident(&mut self, label: &str) -> (String, Span) {
        if self.at(TokenKind::Ident) {
            let t = self.bump();
            (t.lexeme, t.span)
        } else {
            let cur = self.cur().clone();
            self.diagnostics.push(Diagnostic::error(
                "E_SYNTAX",
                cur.span.clone(),
                format!("Expected {label}, found {:?} ({:?}).", cur.kind, cur.lexeme),
            ));
            ("<error>".to_string(), cur.span)
        }
    }

    fn sync_to_item(&mut self) {
        while !self.at(TokenKind::Eof) && !self.at(TokenKind::RBrace) {
            if matches!(
                self.kind(),
                TokenKind::At
                    | TokenKind::KwPub
                    | TokenKind::KwFn
                    | TokenKind::KwUnique
                    | TokenKind::KwView
                    | TokenKind::KwStruct
                    | TokenKind::KwEnum
                    | TokenKind::KwTrait
                    | TokenKind::KwImpl
                    | TokenKind::KwCap
                    | TokenKind::KwType
                    | TokenKind::KwConst
                    | TokenKind::KwStatic
                    | TokenKind::KwExtern
                    | TokenKind::KwUse
                    | TokenKind::KwMod
                    | TokenKind::KwComptime
            ) {
                break;
            }
            self.bump();
        }
    }

    fn sync_to_stmt(&mut self) {
        while !self.at(TokenKind::Eof) && !self.at(TokenKind::RBrace) {
            if self.at(TokenKind::Semi) {
                self.bump();
                break;
            }
            if matches!(
                self.kind(),
                TokenKind::KwLet
                    | TokenKind::KwReturn
                    | TokenKind::KwFail
                    | TokenKind::KwWhile
                    | TokenKind::KwFor
                    | TokenKind::KwWith
            ) {
                break;
            }
            self.bump();
        }
    }

    // -----------------------------------------------------------------------
    // File & Top-level Items
    // -----------------------------------------------------------------------

    fn parse_file(&mut self) -> File {
        let mut items = Vec::new();
        self.skip_semis();
        while !self.at(TokenKind::Eof) {
            let before = self.pos;
            if let Some(item) = self.parse_item() {
                items.push(item);
            } else {
                self.sync_to_item();
                if self.pos == before && !self.at(TokenKind::Eof) {
                    self.bump();
                }
            }
            self.skip_semis();
        }
        File { items }
    }

    fn parse_item(&mut self) -> Option<Item> {
        let start_span = self.cur().span.clone();
        if self.at(TokenKind::KwComptime) {
            self.bump();
            let block = self.parse_block();
            let span = start_span.merge(&block.span);
            return Some(Item {
                attrs: vec![],
                is_pub: false,
                kind: ItemKind::Comptime(block),
                span,
            });
        }

        let attrs = self.parse_attr_list();
        let is_pub = self.eat(TokenKind::KwPub).is_some();

        // Rustism: `async fn`
        if self.at(TokenKind::Ident)
            && self.cur().lexeme == "async"
            && self.peek(1).kind == TokenKind::KwFn
        {
            let async_tok = self.bump();
            let mut del_span = async_tok.span.clone();
            // Include following single space if adjacent
            if self.cur().span.start == del_span.end + 1 {
                del_span.end += 1;
            }
            self.diagnostics.push(rustisms::rustism_async_fn(del_span));
        }

        let kind = match self.kind() {
            TokenKind::KwFn => ItemKind::Fn(self.parse_fn_decl()),
            TokenKind::KwUnique | TokenKind::KwView | TokenKind::KwStruct => {
                ItemKind::Struct(self.parse_struct_decl())
            }
            TokenKind::KwEnum => ItemKind::Enum(self.parse_enum_decl()),
            TokenKind::KwTrait => ItemKind::Trait(self.parse_trait_decl()),
            TokenKind::KwImpl => ItemKind::Impl(self.parse_impl_decl()),
            TokenKind::KwCap => ItemKind::Cap(self.parse_cap_decl()),
            TokenKind::KwType => ItemKind::TypeAlias(self.parse_type_alias()),
            TokenKind::KwConst => ItemKind::Const(self.parse_const_decl()),
            TokenKind::KwStatic => ItemKind::Static(self.parse_static_decl()),
            TokenKind::KwExtern => ItemKind::Extern(self.parse_extern_block()),
            TokenKind::KwUse => ItemKind::Use(self.parse_use_decl()),
            TokenKind::KwMod => ItemKind::Mod(self.parse_mod_decl()),
            _ => {
                self.error_here(format!(
                    "Expected top-level item, found {:?} ({:?}).",
                    self.kind(),
                    self.cur().lexeme
                ));
                return None;
            }
        };

        let end_span = self.tokens[self.pos.saturating_sub(1)].span.clone();
        Some(Item {
            attrs,
            is_pub,
            kind,
            span: start_span.merge(&end_span),
        })
    }

    fn parse_attr_list(&mut self) -> Vec<Attr> {
        let mut attrs = Vec::new();
        while self.at(TokenKind::At) {
            let start = self.bump().span;
            let (name, mut end) = self.expect_ident("attribute name");
            let mut args = Vec::new();
            if self.eat(TokenKind::LParen).is_some() {
                while !self.at(TokenKind::RParen) && !self.at(TokenKind::Eof) {
                    let arg = match self.kind() {
                        TokenKind::Ident => AttrArg::Ident(self.bump().lexeme),
                        TokenKind::IntLit => AttrArg::Int(self.bump().lexeme),
                        TokenKind::FloatLit => AttrArg::Float(self.bump().lexeme),
                        TokenKind::StringLit => AttrArg::Str(self.bump().lexeme),
                        TokenKind::CharLit => AttrArg::Char(self.bump().lexeme),
                        TokenKind::KwTrue => {
                            self.bump();
                            AttrArg::Bool(true)
                        }
                        TokenKind::KwFalse => {
                            self.bump();
                            AttrArg::Bool(false)
                        }
                        _ => {
                            self.error_here("Expected attribute argument.");
                            self.bump();
                            continue;
                        }
                    };
                    args.push(arg);
                    if self.eat(TokenKind::Comma).is_none() {
                        break;
                    }
                }
                end = self.expect(TokenKind::RParen, "`)`").span;
            }
            attrs.push(Attr {
                name,
                args,
                span: start.merge(&end),
            });
            self.skip_semis();
        }
        attrs
    }

    // -----------------------------------------------------------------------
    // Functions, Generics, Parameters & Contracts
    // -----------------------------------------------------------------------

    fn parse_fn_decl(&mut self) -> FnDecl {
        let sig = self.parse_fn_sig();
        let contract = if self.at(TokenKind::KwContract) {
            Some(self.parse_contract())
        } else {
            None
        };
        let body = self.parse_block();
        let span = sig.span.merge(&body.span);
        FnDecl {
            sig,
            contract,
            body,
            span,
        }
    }

    fn parse_fn_sig(&mut self) -> FnSig {
        let start = self.expect(TokenKind::KwFn, "`fn`").span;
        let (name, _) = self.expect_ident("function name");
        let generics = self.parse_generics_opt();
        self.expect(TokenKind::LParen, "`(`");
        let mut params = Vec::new();
        while !self.at(TokenKind::RParen) && !self.at(TokenKind::Eof) {
            params.push(self.parse_param());
            if self.eat(TokenKind::Comma).is_none() {
                break;
            }
        }
        let mut end = self.expect(TokenKind::RParen, "`)`").span;

        let ret = if self.eat(TokenKind::Arrow).is_some() {
            let r = self.parse_ret_type();
            end = r.span.clone();
            Some(r)
        } else {
            None
        };

        let (has_uses_clause, uses, uses_end) = self.parse_uses_opt();
        if let Some(uend) = uses_end {
            end = uend;
        }

        FnSig {
            name,
            generics,
            params,
            ret,
            uses,
            has_uses_clause,
            span: start.merge(&end),
        }
    }

    fn parse_generics_opt(&mut self) -> Vec<GenericParam> {
        let mut params = Vec::new();
        if self.eat(TokenKind::Lt).is_none() {
            return params;
        }
        if self.at_gt_or_shr() {
            self.error_here("Expected at least one generic parameter inside `<>`.");
        }
        while !self.at_gt_or_shr() && !self.at(TokenKind::Eof) {
            // Rustism: lifetime parameter `<'a>`
            if self.at(TokenKind::Lifetime) {
                let lt = self.bump();
                let mut del = lt.span.clone();
                if self.eat(TokenKind::Comma).is_some() {
                    del.end = self.tokens[self.pos - 1].span.end;
                }
                self.diagnostics
                    .push(rustisms::rustism_lifetime(del, &lt.lexeme));
                continue;
            }
            if self.at(TokenKind::KwCap) {
                let start = self.bump().span;
                let (name, end) = self.expect_ident("capability parameter name");
                params.push(GenericParam::Cap {
                    name,
                    span: start.merge(&end),
                });
            } else {
                let (name, start) = self.expect_ident("type parameter name");
                let mut end = start.clone();
                let mut bounds = Vec::new();
                if self.eat(TokenKind::Colon).is_some() {
                    loop {
                        let b = self.parse_type_bound();
                        end = b.span.clone();
                        bounds.push(b);
                        if self.eat(TokenKind::Plus).is_none() {
                            break;
                        }
                    }
                }
                params.push(GenericParam::Type {
                    name,
                    bounds,
                    span: start.merge(&end),
                });
            }
            if self.eat(TokenKind::Comma).is_none() {
                break;
            }
        }
        self.expect_gt();
        params
    }

    fn parse_type_bound(&mut self) -> TypeBound {
        let path = self.parse_type_path();
        let mut end = path.span.clone();
        let args = if self.at(TokenKind::Lt) {
            let (a, a_end) = self.parse_type_args();
            end = a_end;
            a
        } else {
            vec![]
        };
        TypeBound {
            span: path.span.merge(&end),
            path,
            args,
        }
    }

    fn parse_param_mode(&mut self) -> ParamMode {
        if self.eat(TokenKind::KwInout).is_some() {
            ParamMode::Inout
        } else if self.eat(TokenKind::KwTake).is_some() {
            ParamMode::Take
        } else {
            ParamMode::Borrow
        }
    }

    fn parse_param(&mut self) -> Param {
        let start = self.cur().span.clone();
        let mode = self.parse_param_mode();
        if let Some(s_tok) = self.eat(TokenKind::KwSelf) {
            return Param::SelfParam {
                mode,
                span: start.merge(&s_tok.span),
            };
        }
        let (name, _) = self.expect_ident("parameter name");
        self.expect(TokenKind::Colon, "`:`");
        let ty = self.parse_type();
        let span = start.merge(ty.span());
        Param::Named {
            mode,
            name,
            ty,
            span,
        }
    }

    fn parse_ret_type(&mut self) -> RetType {
        let ty = self.parse_non_fn_type();
        let mut end = ty.span().clone();
        let mut errors = Vec::new();
        if self.eat(TokenKind::Bang).is_some() {
            loop {
                let err_path = self.parse_type_path();
                end = err_path.span.clone();
                errors.push(err_path);
                if self.eat(TokenKind::Pipe).is_none() {
                    break;
                }
            }
        }
        RetType {
            span: ty.span().merge(&end),
            ty,
            errors,
        }
    }

    fn parse_uses_opt(&mut self) -> (bool, Vec<TypePath>, Option<Span>) {
        if self.eat(TokenKind::KwUses).is_none() {
            return (false, vec![], None);
        }
        self.expect(TokenKind::LBracket, "`[`");
        let mut caps = Vec::new();
        while !self.at(TokenKind::RBracket) && !self.at(TokenKind::Eof) {
            caps.push(self.parse_type_path());
            if self.eat(TokenKind::Comma).is_none() {
                break;
            }
        }
        let end = self.expect(TokenKind::RBracket, "`]`").span;
        (true, caps, Some(end))
    }

    fn parse_contract(&mut self) -> Contract {
        let start = self.expect(TokenKind::KwContract, "`contract`").span;
        self.expect(TokenKind::LBrace, "`{`");
        self.skip_semis();
        let mut clauses = Vec::new();
        while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
            let before = self.pos;
            let c_start = self.cur().span.clone();
            match self.kind() {
                TokenKind::KwRequire => {
                    self.bump();
                    let e = self.parse_expr();
                    let sp = c_start.merge(&e.span);
                    clauses.push(ContractClause::Require(e, sp));
                }
                TokenKind::KwEnsure => {
                    self.bump();
                    let e = self.parse_expr();
                    let sp = c_start.merge(&e.span);
                    clauses.push(ContractClause::Ensure(e, sp));
                }
                TokenKind::KwOnfail => {
                    self.bump();
                    let e = self.parse_expr();
                    let sp = c_start.merge(&e.span);
                    clauses.push(ContractClause::Onfail(e, sp));
                }
                _ => {
                    self.error_here("Expected `require`, `ensure`, or `onfail` in contract block.");
                    self.sync_to_stmt();
                }
            }
            self.skip_semis();
            if self.pos == before {
                self.bump();
            }
        }
        let end = self.expect(TokenKind::RBrace, "`}`").span;
        Contract {
            clauses,
            span: start.merge(&end),
        }
    }

    // -----------------------------------------------------------------------
    // Struct, Enum, Trait, Impl, Cap, TypeAlias, Const, Static, Extern, Use, Mod
    // -----------------------------------------------------------------------

    fn parse_struct_decl(&mut self) -> StructDecl {
        let start = self.cur().span.clone();
        let modifier = if self.eat(TokenKind::KwUnique).is_some() {
            StructMod::Unique
        } else if self.eat(TokenKind::KwView).is_some() {
            StructMod::View
        } else {
            StructMod::None
        };
        self.expect(TokenKind::KwStruct, "`struct`");
        let (name, _) = self.expect_ident("struct name");
        let generics = self.parse_generics_opt();
        self.expect(TokenKind::LBrace, "`{`");
        self.skip_semis();
        let mut members = Vec::new();
        while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
            let before = self.pos;
            let m_start = self.cur().span.clone();
            if self.eat(TokenKind::KwInvariant).is_some() {
                let expr = self.parse_expr();
                let sp = m_start.merge(&expr.span);
                members.push(StructMember::Invariant(expr, sp));
            } else {
                let is_pub = self.eat(TokenKind::KwPub).is_some();
                let (fname, _) = self.expect_ident("field name");
                self.expect(TokenKind::Colon, "`:`");
                let ty = self.parse_type();
                let sp = m_start.merge(ty.span());
                members.push(StructMember::Field(FieldDecl {
                    is_pub,
                    name: fname,
                    ty,
                    span: sp,
                }));
            }
            self.skip_struct_seps();
            if self.pos == before {
                self.bump();
            }
        }
        let end = self.expect(TokenKind::RBrace, "`}`").span;
        StructDecl {
            modifier,
            name,
            generics,
            members,
            span: start.merge(&end),
        }
    }

    fn parse_enum_decl(&mut self) -> EnumDecl {
        let start = self.expect(TokenKind::KwEnum, "`enum`").span;
        let (name, _) = self.expect_ident("enum name");
        let generics = self.parse_generics_opt();
        self.expect(TokenKind::LBrace, "`{`");
        self.skip_semis();
        let mut variants = Vec::new();
        while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
            let before = self.pos;
            let (vname, vstart) = self.expect_ident("variant name");
            let mut vend = vstart.clone();
            let mut payload = Vec::new();
            if self.eat(TokenKind::LParen).is_some() {
                while !self.at(TokenKind::RParen) && !self.at(TokenKind::Eof) {
                    payload.push(self.parse_type());
                    if self.eat(TokenKind::Comma).is_none() {
                        break;
                    }
                }
                vend = self.expect(TokenKind::RParen, "`)`").span;
            }
            variants.push(EnumVariant {
                name: vname,
                payload,
                span: vstart.merge(&vend),
            });
            self.skip_struct_seps();
            if self.pos == before {
                self.bump();
            }
        }
        let end = self.expect(TokenKind::RBrace, "`}`").span;
        EnumDecl {
            name,
            generics,
            variants,
            span: start.merge(&end),
        }
    }

    fn parse_trait_decl(&mut self) -> TraitDecl {
        let start = self.expect(TokenKind::KwTrait, "`trait`").span;
        let (name, _) = self.expect_ident("trait name");
        let generics = self.parse_generics_opt();
        self.expect(TokenKind::LBrace, "`{`");
        self.skip_semis();
        let mut methods = Vec::new();
        while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
            let before = self.pos;
            methods.push(self.parse_fn_sig());
            self.skip_semis();
            if self.pos == before {
                self.bump();
            }
        }
        let end = self.expect(TokenKind::RBrace, "`}`").span;
        TraitDecl {
            name,
            generics,
            methods,
            span: start.merge(&end),
        }
    }

    fn parse_impl_decl(&mut self) -> ImplDecl {
        let start = self.expect(TokenKind::KwImpl, "`impl`").span;
        let generics = self.parse_generics_opt();
        let target_or_trait = self.parse_named_type();
        let for_type = if self.eat(TokenKind::KwFor).is_some() {
            Some(self.parse_non_fn_type())
        } else {
            None
        };
        let (_, uses, _) = self.parse_uses_opt();
        self.expect(TokenKind::LBrace, "`{`");
        self.skip_semis();
        let mut methods = Vec::new();
        while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
            let attrs = self.parse_attr_list();
            let is_pub = self.eat(TokenKind::KwPub).is_some();
            if self.at(TokenKind::Ident)
                && self.cur().lexeme == "async"
                && self.peek(1).kind == TokenKind::KwFn
            {
                let async_tok = self.bump();
                let mut del_span = async_tok.span.clone();
                if self.cur().span.start == del_span.end + 1 {
                    del_span.end += 1;
                }
                self.diagnostics.push(rustisms::rustism_async_fn(del_span));
            }
            if !self.at(TokenKind::KwFn) {
                self.error_here("Expected `fn` declaration in `impl` block.");
                if self.at(TokenKind::RBrace) || self.at(TokenKind::Eof) {
                    break;
                }
                self.bump();
                self.skip_semis();
                continue;
            }
            let func = self.parse_fn_decl();
            methods.push(ImplMethod {
                attrs,
                is_pub,
                func,
            });
            self.skip_semis();
        }
        let end = self.expect(TokenKind::RBrace, "`}`").span;
        ImplDecl {
            generics,
            target_or_trait,
            for_type,
            uses,
            methods,
            span: start.merge(&end),
        }
    }

    fn parse_cap_decl(&mut self) -> CapDecl {
        let start = self.expect(TokenKind::KwCap, "`cap`").span;
        let (name, _) = self.expect_ident("capability name");
        let (body, end) = if self.eat(TokenKind::Eq).is_some() {
            self.expect(TokenKind::LBracket, "`[`");
            let mut caps = Vec::new();
            while !self.at(TokenKind::RBracket) && !self.at(TokenKind::Eof) {
                caps.push(self.parse_type_path());
                if self.eat(TokenKind::Comma).is_none() {
                    break;
                }
            }
            let e = self.expect(TokenKind::RBracket, "`]`").span;
            (CapBody::Alias(caps), e)
        } else {
            self.expect(TokenKind::LBrace, "`{`");
            self.skip_semis();
            let mut ops = Vec::new();
            while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
                let before = self.pos;
                ops.push(self.parse_fn_sig());
                self.skip_semis();
                if self.pos == before {
                    self.bump();
                }
            }
            let e = self.expect(TokenKind::RBrace, "`}`").span;
            (CapBody::Ops(ops), e)
        };
        CapDecl {
            name,
            body,
            span: start.merge(&end),
        }
    }

    fn parse_type_alias(&mut self) -> TypeAliasDecl {
        let start = self.expect(TokenKind::KwType, "`type`").span;
        let (name, _) = self.expect_ident("type alias name");
        let generics = self.parse_generics_opt();
        self.expect(TokenKind::Eq, "`=`");
        let ty = self.parse_type();
        let span = start.merge(ty.span());
        TypeAliasDecl {
            name,
            generics,
            ty,
            span,
        }
    }

    fn parse_const_decl(&mut self) -> ConstDecl {
        let start = self.expect(TokenKind::KwConst, "`const`").span;
        let (name, _) = self.expect_ident("const name");
        self.expect(TokenKind::Colon, "`:`");
        let ty = self.parse_type();
        self.expect(TokenKind::Eq, "`=`");
        let value = self.parse_expr();
        let span = start.merge(&value.span);
        ConstDecl {
            name,
            ty,
            value,
            span,
        }
    }

    fn parse_static_decl(&mut self) -> StaticDecl {
        let start = self.expect(TokenKind::KwStatic, "`static`").span;
        let is_mut = self.eat(TokenKind::KwMut).is_some();
        let (name, _) = self.expect_ident("static name");
        self.expect(TokenKind::Colon, "`:`");
        let ty = self.parse_type();
        self.expect(TokenKind::Eq, "`=`");
        let value = self.parse_expr();
        let span = start.merge(&value.span);
        StaticDecl {
            is_mut,
            name,
            ty,
            value,
            span,
        }
    }

    fn parse_extern_block(&mut self) -> ExternBlock {
        let start = self.expect(TokenKind::KwExtern, "`extern`").span;
        let abi = self
            .expect(TokenKind::StringLit, "ABI string literal")
            .lexeme;
        self.expect(TokenKind::LBrace, "`{`");
        self.skip_semis();
        let mut sigs = Vec::new();
        while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
            let before = self.pos;
            sigs.push(self.parse_fn_sig());
            self.skip_semis();
            if self.pos == before {
                self.bump();
            }
        }
        let end = self.expect(TokenKind::RBrace, "`}`").span;
        ExternBlock {
            abi,
            sigs,
            span: start.merge(&end),
        }
    }

    fn parse_use_decl(&mut self) -> UseDecl {
        let start = self.expect(TokenKind::KwUse, "`use`").span;
        let (first, mut end) = self.expect_ident("module path");
        let mut prefix = vec![first];
        let mut group = None;

        while self.at(TokenKind::Dot) || self.at(TokenKind::ColonColon) {
            if self.at(TokenKind::ColonColon) {
                let cc = self.bump();
                self.diagnostics
                    .push(rustisms::rustism_double_colon(cc.span));
            } else {
                self.bump();
            }
            if self.eat(TokenKind::LBrace).is_some() {
                let mut names = Vec::new();
                while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
                    let (n, _) = self.expect_ident("imported symbol");
                    names.push(n);
                    if self.eat(TokenKind::Comma).is_none() {
                        break;
                    }
                }
                end = self.expect(TokenKind::RBrace, "`}`").span;
                group = Some(names);
                break;
            } else {
                let (seg, seg_sp) = self.expect_ident("path segment");
                end = seg_sp;
                prefix.push(seg);
            }
        }

        UseDecl {
            tree: UseTree { prefix, group },
            span: start.merge(&end),
        }
    }

    fn parse_mod_decl(&mut self) -> ModDecl {
        let start = self.expect(TokenKind::KwMod, "`mod`").span;
        let (name, mut end) = self.expect_ident("module name");
        let items = if self.eat(TokenKind::LBrace).is_some() {
            let mut body = Vec::new();
            self.skip_semis();
            while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
                let before = self.pos;
                if let Some(it) = self.parse_item() {
                    body.push(it);
                } else {
                    self.sync_to_item();
                    if self.pos == before && !self.at(TokenKind::RBrace) {
                        self.bump();
                    }
                }
                self.skip_semis();
            }
            end = self.expect(TokenKind::RBrace, "`}`").span;
            Some(body)
        } else {
            None
        };
        ModDecl {
            name,
            items,
            span: start.merge(&end),
        }
    }

    // -----------------------------------------------------------------------
    // Types
    // -----------------------------------------------------------------------

    fn parse_type(&mut self) -> TypeExpr {
        if self.at(TokenKind::KwFn) {
            self.parse_fn_type()
        } else {
            self.parse_non_fn_type()
        }
    }

    fn parse_fn_type(&mut self) -> TypeExpr {
        let start = self.expect(TokenKind::KwFn, "`fn`").span;
        self.expect(TokenKind::LParen, "`(`");
        let mut params = Vec::new();
        while !self.at(TokenKind::RParen) && !self.at(TokenKind::Eof) {
            let mode = self.parse_param_mode();
            let ty = self.parse_type();
            params.push(FnParamType { mode, ty });
            if self.eat(TokenKind::Comma).is_none() {
                break;
            }
        }
        let mut end = self.expect(TokenKind::RParen, "`)`").span;
        let ret = if self.eat(TokenKind::Arrow).is_some() {
            let r = self.parse_ret_type();
            end = r.span.clone();
            Some(Box::new(r))
        } else {
            None
        };
        let (_, uses, uses_end) = self.parse_uses_opt();
        if let Some(uend) = uses_end {
            end = uend;
        }
        TypeExpr::Fn {
            params,
            ret,
            uses,
            span: start.merge(&end),
        }
    }

    fn parse_non_fn_type(&mut self) -> TypeExpr {
        // Rustism: `&T`, `&mut T`, `&'a T`
        if self.at(TokenKind::Amp) {
            let amp = self.bump();
            let mut err_span = amp.span.clone();
            if self.at(TokenKind::Lifetime) {
                let lt = self.bump();
                self.diagnostics
                    .push(rustisms::rustism_lifetime(lt.span.clone(), &lt.lexeme));
            }
            let is_mut = if let Some(m) = self.eat(TokenKind::KwMut) {
                err_span = err_span.merge(&m.span);
                true
            } else {
                false
            };
            self.diagnostics
                .push(rustisms::rustism_ref_borrow(err_span, is_mut, true));
            return self.parse_non_fn_type();
        }
        // Rustism: `dyn Trait` / `impl Trait` in type position
        if (self.at(TokenKind::Ident)
            && self.cur().lexeme == "dyn"
            && self.peek(1).kind == TokenKind::Ident)
            || (self.at(TokenKind::KwImpl) && self.peek(1).kind == TokenKind::Ident)
        {
            let kw = self.bump();
            self.diagnostics
                .push(rustisms::rustism_dyn_impl_trait(kw.span, &kw.lexeme));
            return self.parse_named_type();
        }

        match self.kind() {
            TokenKind::KwStatic => {
                let start = self.bump().span;
                let inner = self.parse_named_type();
                let sp = start.merge(inner.span());
                TypeExpr::Static {
                    inner: Box::new(inner),
                    span: sp,
                }
            }
            TokenKind::LParen => {
                let start = self.bump().span;
                let mut elems = Vec::new();
                while !self.at(TokenKind::RParen) && !self.at(TokenKind::Eof) {
                    elems.push(self.parse_type());
                    if self.eat(TokenKind::Comma).is_none() {
                        break;
                    }
                }
                let end = self.expect(TokenKind::RParen, "`)`").span;
                TypeExpr::Tuple {
                    elems,
                    span: start.merge(&end),
                }
            }
            TokenKind::LBracket => {
                let start = self.bump().span;
                let elem = self.parse_type();
                self.expect(TokenKind::Semi, "`;`");
                let len = self.parse_expr();
                let end = self.expect(TokenKind::RBracket, "`]`").span;
                TypeExpr::Array {
                    elem: Box::new(elem),
                    len: Box::new(len),
                    span: start.merge(&end),
                }
            }
            TokenKind::Ident => self.parse_named_type(),
            _ => {
                let sp = self.cur().span.clone();
                self.error_here(format!(
                    "Expected type, found {:?} ({:?}).",
                    self.kind(),
                    self.cur().lexeme
                ));
                TypeExpr::Error(sp)
            }
        }
    }

    fn parse_named_type(&mut self) -> TypeExpr {
        let path = self.parse_type_path();
        let mut end = path.span.clone();
        let args = if self.at(TokenKind::Lt) {
            let (a, a_end) = self.parse_type_args();
            end = a_end;
            a
        } else {
            vec![]
        };
        TypeExpr::Named {
            span: path.span.merge(&end),
            path,
            args,
        }
    }

    fn parse_type_path(&mut self) -> TypePath {
        let (first, start) = self.expect_ident("type name");
        let mut end = start.clone();
        let mut segments = vec![first];
        while self.at(TokenKind::Dot) || self.at(TokenKind::ColonColon) {
            if self.at(TokenKind::ColonColon) {
                let cc = self.bump();
                self.diagnostics
                    .push(rustisms::rustism_double_colon(cc.span));
            } else {
                self.bump();
            }
            let (seg, sp) = self.expect_ident("type path segment");
            end = sp;
            segments.push(seg);
        }
        TypePath {
            segments,
            span: start.merge(&end),
        }
    }

    fn parse_type_args(&mut self) -> (Vec<TypeExpr>, Span) {
        self.expect(TokenKind::Lt, "`<`");
        let mut args = Vec::new();
        while !self.at_gt_or_shr() && !self.at(TokenKind::Eof) {
            if self.at(TokenKind::Lifetime) {
                let lt = self.bump();
                self.diagnostics
                    .push(rustisms::rustism_lifetime(lt.span, &lt.lexeme));
                self.eat(TokenKind::Comma);
                continue;
            }
            args.push(self.parse_type());
            if self.eat(TokenKind::Comma).is_none() {
                break;
            }
        }
        let end = self.expect_gt().span;
        (args, end)
    }

    // -----------------------------------------------------------------------
    // Blocks & Statements
    // -----------------------------------------------------------------------

    fn parse_block(&mut self) -> Block {
        let start = self.expect(TokenKind::LBrace, "`{`").span;
        self.skip_semis();
        let mut stmts = Vec::new();
        while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
            let before = self.pos;
            stmts.push(self.parse_stmt());
            if self.at(TokenKind::Semi) {
                self.skip_semis();
            } else if !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
                self.error_here("Expected newline or `;` between statements.");
                self.sync_to_stmt();
                if self.pos == before {
                    self.bump();
                }
            }
        }
        let end = self.expect(TokenKind::RBrace, "`}`").span;
        Block {
            stmts,
            span: start.merge(&end),
        }
    }

    fn parse_stmt(&mut self) -> Stmt {
        let start = self.cur().span.clone();
        let kind = match self.kind() {
            TokenKind::KwLet => {
                self.bump();
                let is_mut = self.eat(TokenKind::KwMut).is_some();
                let pattern = self.parse_pattern();
                let ty = if self.eat(TokenKind::Colon).is_some() {
                    Some(self.parse_type())
                } else {
                    None
                };
                self.expect(TokenKind::Eq, "`=`");
                let value = self.parse_expr();
                StmtKind::Let {
                    is_mut,
                    pattern,
                    ty,
                    value,
                }
            }
            TokenKind::KwReturn => {
                self.bump();
                let val = if self.starts_expr() {
                    Some(self.parse_expr())
                } else {
                    None
                };
                StmtKind::Return(val)
            }
            TokenKind::KwFail => {
                self.bump();
                StmtKind::Fail(self.parse_expr())
            }
            TokenKind::KwBreak => {
                self.bump();
                StmtKind::Break
            }
            TokenKind::KwContinue => {
                self.bump();
                StmtKind::Continue
            }
            TokenKind::KwWhile => {
                self.bump();
                let cond = self.parse_expr_no_brace_struct();
                let mut clauses = Vec::new();
                while self.at(TokenKind::KwInvariant) || self.at(TokenKind::KwDecreases) {
                    let c_start = self.cur().span.clone();
                    if self.eat(TokenKind::KwInvariant).is_some() {
                        let e = self.parse_expr_no_brace_struct();
                        let sp = c_start.merge(&e.span);
                        clauses.push(LoopClause::Invariant(e, sp));
                    } else {
                        self.bump();
                        let e = self.parse_expr_no_brace_struct();
                        let sp = c_start.merge(&e.span);
                        clauses.push(LoopClause::Decreases(e, sp));
                    }
                }
                let body = self.parse_block();
                StmtKind::While {
                    cond,
                    clauses,
                    body,
                }
            }
            TokenKind::KwFor => {
                self.bump();
                let is_inout = self.eat(TokenKind::KwInout).is_some();
                let pattern = self.parse_pattern();
                self.expect(TokenKind::KwIn, "`in`");
                let iter = self.parse_expr_no_brace_struct();
                let body = self.parse_block();
                StmtKind::For {
                    is_inout,
                    pattern,
                    iter,
                    body,
                }
            }
            TokenKind::KwWith => {
                self.bump();
                self.expect(TokenKind::LBrace, "`{`");
                self.skip_semis();
                let mut bindings = Vec::new();
                while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
                    let (cap_name, b_start) = self.expect_ident("capability name");
                    self.expect(TokenKind::Colon, "`:`");
                    let is_inout = self.eat(TokenKind::KwInout).is_some();
                    let value = self.parse_expr();
                    let sp = b_start.merge(&value.span);
                    bindings.push(WithBinding {
                        cap_name,
                        is_inout,
                        value,
                        span: sp,
                    });
                    if self.at(TokenKind::Comma) || self.at(TokenKind::Semi) {
                        self.skip_struct_seps();
                    } else {
                        break;
                    }
                }
                self.expect(TokenKind::RBrace, "`}`");
                let body = self.parse_block();
                StmtKind::With { bindings, body }
            }
            _ => {
                let expr = self.parse_expr();
                if self.eat(TokenKind::Eq).is_some() {
                    let value = self.parse_expr();
                    StmtKind::Assign {
                        target: expr,
                        value,
                    }
                } else {
                    StmtKind::Expr(expr)
                }
            }
        };
        let end = self.tokens[self.pos.saturating_sub(1)].span.clone();
        Stmt {
            kind,
            span: start.merge(&end),
        }
    }

    // -----------------------------------------------------------------------
    // Expressions
    // -----------------------------------------------------------------------

    fn starts_expr(&self) -> bool {
        use TokenKind::*;
        matches!(
            self.kind(),
            PipePipe
                | Pipe
                | Minus
                | Bang
                | Amp
                | Star
                | IntLit
                | FloatLit
                | StringLit
                | CharLit
                | KwTrue
                | KwFalse
                | Ident
                | KwSelf
                | LParen
                | LBracket
                | KwIf
                | KwMatch
                | KwUnsafe
                | KwComptime
                | LBrace
        )
    }

    fn parse_expr_no_brace_struct(&mut self) -> Expr {
        let prev = self.allow_brace_struct_hint;
        self.allow_brace_struct_hint = false;
        let e = self.parse_expr();
        self.allow_brace_struct_hint = prev;
        e
    }

    fn parse_expr(&mut self) -> Expr {
        if self.at(TokenKind::PipePipe) || self.at(TokenKind::Pipe) {
            self.parse_closure()
        } else {
            self.parse_or_expr()
        }
    }

    fn parse_closure(&mut self) -> Expr {
        let start = self.cur().span.clone();
        let mut params = Vec::new();
        if self.eat(TokenKind::PipePipe).is_none() {
            self.expect(TokenKind::Pipe, "`|`");
            while !self.at(TokenKind::Pipe) && !self.at(TokenKind::Eof) {
                let p_start = self.cur().span.clone();
                let is_inout = self.eat(TokenKind::KwInout).is_some();
                let (name, p_end) = self.expect_ident("closure parameter");
                params.push(ClosureParam {
                    is_inout,
                    name,
                    span: p_start.merge(&p_end),
                });
                if self.eat(TokenKind::Comma).is_none() {
                    break;
                }
            }
            self.expect(TokenKind::Pipe, "`|`");
        }
        let body = self.parse_expr();
        let span = start.merge(&body.span);
        Expr {
            kind: ExprKind::Closure {
                params,
                body: Box::new(body),
            },
            span,
        }
    }

    fn parse_or_expr(&mut self) -> Expr {
        let mut lhs = self.parse_and_expr();
        while self.eat(TokenKind::PipePipe).is_some() {
            let rhs = self.parse_and_expr();
            let sp = lhs.span.merge(&rhs.span);
            lhs = Expr {
                kind: ExprKind::Binary {
                    op: BinaryOp::Or,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: sp,
            };
        }
        lhs
    }

    fn parse_and_expr(&mut self) -> Expr {
        let mut lhs = self.parse_cmp_expr();
        while self.eat(TokenKind::AmpAmp).is_some() {
            let rhs = self.parse_cmp_expr();
            let sp = lhs.span.merge(&rhs.span);
            lhs = Expr {
                kind: ExprKind::Binary {
                    op: BinaryOp::And,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: sp,
            };
        }
        lhs
    }

    fn parse_cmp_expr(&mut self) -> Expr {
        let lhs = self.parse_range_expr();
        let op = match self.kind() {
            TokenKind::EqEq => Some(BinaryOp::Eq),
            TokenKind::BangEq => Some(BinaryOp::Ne),
            TokenKind::Lt => Some(BinaryOp::Lt),
            TokenKind::LtEq => Some(BinaryOp::Le),
            TokenKind::Gt => Some(BinaryOp::Gt),
            TokenKind::GtEq => Some(BinaryOp::Ge),
            _ => None,
        };
        if let Some(op) = op {
            self.bump();
            let rhs = self.parse_range_expr();
            let sp = lhs.span.merge(&rhs.span);
            Expr {
                kind: ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: sp,
            }
        } else {
            lhs
        }
    }

    fn parse_range_expr(&mut self) -> Expr {
        let lhs = self.parse_bitor_expr();
        if self.eat(TokenKind::DotDot).is_some() {
            let rhs = self.parse_bitor_expr();
            let sp = lhs.span.merge(&rhs.span);
            Expr {
                kind: ExprKind::Binary {
                    op: BinaryOp::Range,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: sp,
            }
        } else {
            lhs
        }
    }

    fn parse_bitor_expr(&mut self) -> Expr {
        let mut lhs = self.parse_bitxor_expr();
        while self.eat(TokenKind::Pipe).is_some() {
            let rhs = self.parse_bitxor_expr();
            let sp = lhs.span.merge(&rhs.span);
            lhs = Expr {
                kind: ExprKind::Binary {
                    op: BinaryOp::BitOr,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: sp,
            };
        }
        lhs
    }

    fn parse_bitxor_expr(&mut self) -> Expr {
        let mut lhs = self.parse_bitand_expr();
        while self.eat(TokenKind::Caret).is_some() {
            let rhs = self.parse_bitand_expr();
            let sp = lhs.span.merge(&rhs.span);
            lhs = Expr {
                kind: ExprKind::Binary {
                    op: BinaryOp::BitXor,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: sp,
            };
        }
        lhs
    }

    fn parse_bitand_expr(&mut self) -> Expr {
        let mut lhs = self.parse_shift_expr();
        while self.eat(TokenKind::Amp).is_some() {
            let rhs = self.parse_shift_expr();
            let sp = lhs.span.merge(&rhs.span);
            lhs = Expr {
                kind: ExprKind::Binary {
                    op: BinaryOp::BitAnd,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: sp,
            };
        }
        lhs
    }

    fn parse_shift_expr(&mut self) -> Expr {
        let mut lhs = self.parse_add_expr();
        loop {
            let op = match self.kind() {
                TokenKind::Shl => BinaryOp::Shl,
                TokenKind::Shr => BinaryOp::Shr,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_add_expr();
            let sp = lhs.span.merge(&rhs.span);
            lhs = Expr {
                kind: ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: sp,
            };
        }
        lhs
    }

    fn parse_add_expr(&mut self) -> Expr {
        let mut lhs = self.parse_mul_expr();
        loop {
            let op = match self.kind() {
                TokenKind::Plus => BinaryOp::Add,
                TokenKind::Minus => BinaryOp::Sub,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_mul_expr();
            let sp = lhs.span.merge(&rhs.span);
            lhs = Expr {
                kind: ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: sp,
            };
        }
        lhs
    }

    fn parse_mul_expr(&mut self) -> Expr {
        let mut lhs = self.parse_unary_expr();
        loop {
            let op = match self.kind() {
                TokenKind::Star => BinaryOp::Mul,
                TokenKind::Slash => BinaryOp::Div,
                TokenKind::Percent => BinaryOp::Rem,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_unary_expr();
            let sp = lhs.span.merge(&rhs.span);
            lhs = Expr {
                kind: ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: sp,
            };
        }
        lhs
    }

    fn parse_unary_expr(&mut self) -> Expr {
        match self.kind() {
            TokenKind::Minus => {
                let start = self.bump().span;
                let expr = self.parse_unary_expr();
                let sp = start.merge(&expr.span);
                Expr {
                    kind: ExprKind::Unary {
                        op: UnaryOp::Neg,
                        expr: Box::new(expr),
                    },
                    span: sp,
                }
            }
            TokenKind::Bang => {
                let start = self.bump().span;
                let expr = self.parse_unary_expr();
                let sp = start.merge(&expr.span);
                Expr {
                    kind: ExprKind::Unary {
                        op: UnaryOp::Not,
                        expr: Box::new(expr),
                    },
                    span: sp,
                }
            }
            // Rustism: `&x` / `&mut x`
            TokenKind::Amp => {
                let amp = self.bump();
                let mut err_span = amp.span.clone();
                let is_mut = if let Some(m) = self.eat(TokenKind::KwMut) {
                    err_span = err_span.merge(&m.span);
                    if self.cur().span.start == err_span.end + 1 {
                        err_span.end += 1;
                    }
                    true
                } else {
                    false
                };
                self.diagnostics
                    .push(rustisms::rustism_ref_borrow(err_span, is_mut, false));
                self.parse_unary_expr()
            }
            // Rustism: `*x`
            TokenKind::Star => {
                let star = self.bump();
                self.diagnostics.push(rustisms::rustism_deref(star.span));
                self.parse_unary_expr()
            }
            _ => self.parse_postfix_expr(),
        }
    }

    fn parse_postfix_expr(&mut self) -> Expr {
        let mut expr = self.parse_primary();
        loop {
            match self.kind() {
                TokenKind::Dot => {
                    self.bump();
                    if let Some(aw) = self.eat(TokenKind::KwAwait) {
                        let sp = expr.span.merge(&aw.span);
                        expr = Expr {
                            kind: ExprKind::Await(Box::new(expr)),
                            span: sp,
                        };
                    } else {
                        let (field, fsp) = self.expect_ident("field or method name");
                        let sp = expr.span.merge(&fsp);
                        expr = Expr {
                            kind: ExprKind::Field {
                                base: Box::new(expr),
                                field,
                            },
                            span: sp,
                        };
                    }
                }
                // Rustism: `::` or `::<T>`
                TokenKind::ColonColon => {
                    let cc = self.bump();
                    if self.at(TokenKind::Lt) {
                        let (_, gt_span) = self.parse_type_args();
                        self.diagnostics
                            .push(rustisms::rustism_turbofish(cc.span.merge(&gt_span)));
                    } else {
                        self.diagnostics
                            .push(rustisms::rustism_double_colon(cc.span));
                        let (field, fsp) = self.expect_ident("associated item name");
                        let sp = expr.span.merge(&fsp);
                        expr = Expr {
                            kind: ExprKind::Field {
                                base: Box::new(expr),
                                field,
                            },
                            span: sp,
                        };
                    }
                }
                // Rustism: macro `ident!(...)` or `ident![...]`
                TokenKind::Bang
                    if matches!(self.peek(1).kind, TokenKind::LParen | TokenKind::LBracket) =>
                {
                    let bang = self.bump();
                    let open = self.bump();
                    let close_kind = if open.kind == TokenKind::LParen {
                        TokenKind::RParen
                    } else {
                        TokenKind::RBracket
                    };
                    let mut depth = 1usize;
                    let mut last_span = open.span.clone();
                    while !self.at(TokenKind::Eof) && depth > 0 {
                        if self.kind() == open.kind {
                            depth += 1;
                        } else if self.kind() == close_kind {
                            depth -= 1;
                        }
                        last_span = self.bump().span;
                    }
                    let name = match &expr.kind {
                        ExprKind::Ident(s) => s.clone(),
                        _ => "macro".to_string(),
                    };
                    let sp = expr.span.merge(&last_span);
                    self.diagnostics
                        .push(rustisms::rustism_macro(bang.span.merge(&last_span), &name));
                    expr = Expr {
                        kind: ExprKind::Error,
                        span: sp,
                    };
                }
                // Rustism: `x as u64`
                TokenKind::Ident
                    if self.cur().lexeme == "as" && self.peek(1).kind == TokenKind::Ident =>
                {
                    let as_tok = self.bump();
                    let (ty_name, ty_sp) = self.expect_ident("target type");
                    let sp = as_tok.span.merge(&ty_sp);
                    self.diagnostics
                        .push(rustisms::rustism_as_cast(sp.clone(), &ty_name));
                    expr = Expr {
                        kind: ExprKind::Error,
                        span: expr.span.merge(&sp),
                    };
                }
                // Rustism: `Foo { a: 1 }`
                TokenKind::LBrace
                    if self.allow_brace_struct_hint
                        && matches!(expr.kind, ExprKind::Ident(_) | ExprKind::Field { .. })
                        && (self.peek(1).kind == TokenKind::RBrace
                            || (self.peek(1).kind == TokenKind::Ident
                                && self.peek(2).kind == TokenKind::Colon)) =>
                {
                    let open = self.bump().span;
                    let mut args = Vec::new();
                    self.skip_semis();
                    while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
                        args.push(self.parse_call_arg());
                        if self.at(TokenKind::Comma) || self.at(TokenKind::Semi) {
                            self.skip_struct_seps();
                        } else {
                            break;
                        }
                    }
                    let close = self.expect(TokenKind::RBrace, "`}`").span;
                    let type_name = match &expr.kind {
                        ExprKind::Ident(s) => s.clone(),
                        _ => "Struct".to_string(),
                    };
                    self.diagnostics.push(rustisms::rustism_brace_struct(
                        open,
                        close.clone(),
                        &type_name,
                    ));
                    let sp = expr.span.merge(&close);
                    expr = Expr {
                        kind: ExprKind::Call {
                            callee: Box::new(expr),
                            args,
                        },
                        span: sp,
                    };
                }
                TokenKind::Question => {
                    let q = self.bump().span;
                    let sp = expr.span.merge(&q);
                    expr = Expr {
                        kind: ExprKind::Try(Box::new(expr)),
                        span: sp,
                    };
                }
                TokenKind::LBracket => {
                    self.bump();
                    let prev_hint = self.allow_brace_struct_hint;
                    self.allow_brace_struct_hint = true;
                    let index = self.parse_expr();
                    self.allow_brace_struct_hint = prev_hint;
                    let end = self.expect(TokenKind::RBracket, "`]`").span;
                    let sp = expr.span.merge(&end);
                    expr = Expr {
                        kind: ExprKind::Index {
                            base: Box::new(expr),
                            index: Box::new(index),
                        },
                        span: sp,
                    };
                }
                TokenKind::LParen => {
                    self.bump();
                    let prev_hint = self.allow_brace_struct_hint;
                    self.allow_brace_struct_hint = true;
                    let mut args = Vec::new();
                    while !self.at(TokenKind::RParen) && !self.at(TokenKind::Eof) {
                        args.push(self.parse_call_arg());
                        if self.eat(TokenKind::Comma).is_none() {
                            break;
                        }
                    }
                    self.allow_brace_struct_hint = prev_hint;
                    let end = self.expect(TokenKind::RParen, "`)`").span;
                    let sp = expr.span.merge(&end);
                    expr = Expr {
                        kind: ExprKind::Call {
                            callee: Box::new(expr),
                            args,
                        },
                        span: sp,
                    };
                }
                _ => break,
            }
        }
        expr
    }

    fn parse_call_arg(&mut self) -> CallArg {
        let start = self.cur().span.clone();
        if self.at(TokenKind::Ident) && self.peek(1).kind == TokenKind::Colon {
            let name = self.bump().lexeme;
            self.bump(); // `:`
            let is_inout = self.eat(TokenKind::KwInout).is_some();
            let value = self.parse_expr();
            let sp = start.merge(&value.span);
            CallArg {
                name: Some(name),
                is_inout,
                value,
                span: sp,
            }
        } else {
            let is_inout = self.eat(TokenKind::KwInout).is_some();
            let value = self.parse_expr();
            let sp = start.merge(&value.span);
            CallArg {
                name: None,
                is_inout,
                value,
                span: sp,
            }
        }
    }

    fn parse_primary(&mut self) -> Expr {
        let tok = self.cur().clone();
        match tok.kind {
            TokenKind::Ident => {
                self.bump();
                Expr {
                    kind: ExprKind::Ident(tok.lexeme),
                    span: tok.span,
                }
            }
            TokenKind::KwSelf => {
                self.bump();
                Expr {
                    kind: ExprKind::SelfRef,
                    span: tok.span,
                }
            }
            TokenKind::IntLit => {
                self.bump();
                Expr {
                    kind: ExprKind::Int(tok.lexeme),
                    span: tok.span,
                }
            }
            TokenKind::FloatLit => {
                self.bump();
                Expr {
                    kind: ExprKind::Float(tok.lexeme),
                    span: tok.span,
                }
            }
            TokenKind::StringLit => {
                self.bump();
                Expr {
                    kind: ExprKind::Str(tok.lexeme),
                    span: tok.span,
                }
            }
            TokenKind::CharLit => {
                self.bump();
                Expr {
                    kind: ExprKind::Char(tok.lexeme),
                    span: tok.span,
                }
            }
            TokenKind::KwTrue => {
                self.bump();
                Expr {
                    kind: ExprKind::Bool(true),
                    span: tok.span,
                }
            }
            TokenKind::KwFalse => {
                self.bump();
                Expr {
                    kind: ExprKind::Bool(false),
                    span: tok.span,
                }
            }
            TokenKind::LParen => {
                let start = self.bump().span;
                let prev_hint = self.allow_brace_struct_hint;
                self.allow_brace_struct_hint = true;
                let mut elems = Vec::new();
                while !self.at(TokenKind::RParen) && !self.at(TokenKind::Eof) {
                    elems.push(self.parse_expr());
                    if self.eat(TokenKind::Comma).is_none() {
                        break;
                    }
                }
                self.allow_brace_struct_hint = prev_hint;
                let end = self.expect(TokenKind::RParen, "`)`").span;
                Expr {
                    kind: ExprKind::Tuple(elems),
                    span: start.merge(&end),
                }
            }
            TokenKind::LBracket => {
                let start = self.bump().span;
                let prev_hint = self.allow_brace_struct_hint;
                self.allow_brace_struct_hint = true;
                let kind = if self.at(TokenKind::RBracket) {
                    ExprKind::Array(vec![])
                } else {
                    let first = self.parse_expr();
                    if self.eat(TokenKind::Semi).is_some() {
                        let count = self.parse_expr();
                        ExprKind::ArrayRepeat {
                            elem: Box::new(first),
                            count: Box::new(count),
                        }
                    } else {
                        let mut elems = vec![first];
                        while self.eat(TokenKind::Comma).is_some() {
                            if self.at(TokenKind::RBracket) || self.at(TokenKind::Eof) {
                                break;
                            }
                            elems.push(self.parse_expr());
                        }
                        ExprKind::Array(elems)
                    }
                };
                self.allow_brace_struct_hint = prev_hint;
                let end = self.expect(TokenKind::RBracket, "`]`").span;
                Expr {
                    kind,
                    span: start.merge(&end),
                }
            }
            TokenKind::KwIf => self.parse_if_expr(),
            TokenKind::KwMatch => self.parse_match_expr(),
            TokenKind::KwUnsafe => {
                let start = self.bump().span;
                let block = self.parse_block();
                let sp = start.merge(&block.span);
                Expr {
                    kind: ExprKind::Unsafe(block),
                    span: sp,
                }
            }
            TokenKind::KwComptime => {
                let start = self.bump().span;
                let block = self.parse_block();
                let sp = start.merge(&block.span);
                Expr {
                    kind: ExprKind::Comptime(block),
                    span: sp,
                }
            }
            TokenKind::LBrace => {
                let block = self.parse_block();
                let sp = block.span.clone();
                Expr {
                    kind: ExprKind::Block(block),
                    span: sp,
                }
            }
            _ => {
                self.error_here(format!(
                    "Expected expression, found {:?} ({:?}).",
                    tok.kind, tok.lexeme
                ));
                if !self.at(TokenKind::Eof)
                    && !self.at(TokenKind::RBrace)
                    && !self.at(TokenKind::Semi)
                {
                    self.bump();
                }
                Expr {
                    kind: ExprKind::Error,
                    span: tok.span,
                }
            }
        }
    }

    fn parse_if_expr(&mut self) -> Expr {
        let start = self.expect(TokenKind::KwIf, "`if`").span;
        let cond = self.parse_expr_no_brace_struct();
        let then_block = self.parse_block();
        let mut end = then_block.span.clone();
        let else_branch = if self.eat(TokenKind::KwElse).is_some() {
            let eb = if self.at(TokenKind::KwIf) {
                self.parse_if_expr()
            } else {
                let b = self.parse_block();
                let sp = b.span.clone();
                Expr {
                    kind: ExprKind::Block(b),
                    span: sp,
                }
            };
            end = eb.span.clone();
            Some(Box::new(eb))
        } else {
            None
        };
        Expr {
            kind: ExprKind::If {
                cond: Box::new(cond),
                then_block,
                else_branch,
            },
            span: start.merge(&end),
        }
    }

    fn parse_match_expr(&mut self) -> Expr {
        let start = self.expect(TokenKind::KwMatch, "`match`").span;
        let scrutinee = self.parse_expr_no_brace_struct();
        self.expect(TokenKind::LBrace, "`{`");
        self.skip_semis();
        let mut arms = Vec::new();
        while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
            let before = self.pos;
            let a_start = self.cur().span.clone();
            let pattern = self.parse_pattern();
            self.expect(TokenKind::FatArrow, "`=>`");
            let body = match self.kind() {
                TokenKind::KwFail => {
                    self.bump();
                    ArmBody::Fail(self.parse_expr())
                }
                TokenKind::KwReturn => {
                    self.bump();
                    let val = if self.starts_expr() {
                        Some(self.parse_expr())
                    } else {
                        None
                    };
                    ArmBody::Return(val)
                }
                TokenKind::KwBreak => {
                    self.bump();
                    ArmBody::Break
                }
                TokenKind::KwContinue => {
                    self.bump();
                    ArmBody::Continue
                }
                _ => ArmBody::Expr(self.parse_expr()),
            };
            let a_end = self.tokens[self.pos.saturating_sub(1)].span.clone();
            arms.push(MatchArm {
                pattern,
                body,
                span: a_start.merge(&a_end),
            });
            if self.at(TokenKind::Comma) || self.at(TokenKind::Semi) {
                self.skip_struct_seps();
            } else if !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
                self.error_here("Expected `,` or newline after match arm.");
                self.sync_to_stmt();
            }
            if self.pos == before {
                self.bump();
            }
        }
        let end = self.expect(TokenKind::RBrace, "`}`").span;
        Expr {
            kind: ExprKind::Match {
                scrutinee: Box::new(scrutinee),
                arms,
            },
            span: start.merge(&end),
        }
    }

    // -----------------------------------------------------------------------
    // Patterns
    // -----------------------------------------------------------------------

    fn parse_pattern(&mut self) -> Pattern {
        let tok = self.cur().clone();
        match tok.kind {
            TokenKind::Ident => {
                self.bump();
                let mut segments = vec![tok.lexeme];
                let mut end = tok.span.clone();
                while self.at(TokenKind::Dot) || self.at(TokenKind::ColonColon) {
                    if self.at(TokenKind::ColonColon) {
                        let cc = self.bump();
                        self.diagnostics
                            .push(rustisms::rustism_double_colon(cc.span));
                    } else {
                        self.bump();
                    }
                    let (seg, sp) = self.expect_ident("pattern segment");
                    end = sp;
                    segments.push(seg);
                }
                if self.eat(TokenKind::LParen).is_some() {
                    let mut args = Vec::new();
                    while !self.at(TokenKind::RParen) && !self.at(TokenKind::Eof) {
                        args.push(self.parse_pattern());
                        if self.eat(TokenKind::Comma).is_none() {
                            break;
                        }
                    }
                    end = self.expect(TokenKind::RParen, "`)`").span;
                    Pattern {
                        kind: PatternKind::Call {
                            path: segments,
                            args,
                        },
                        span: tok.span.merge(&end),
                    }
                } else if segments.len() == 1 {
                    Pattern {
                        kind: PatternKind::Ident(segments.pop().unwrap()),
                        span: tok.span,
                    }
                } else {
                    Pattern {
                        kind: PatternKind::Path(segments),
                        span: tok.span.merge(&end),
                    }
                }
            }
            TokenKind::IntLit => {
                self.bump();
                Pattern {
                    kind: PatternKind::Int(tok.lexeme),
                    span: tok.span,
                }
            }
            TokenKind::FloatLit => {
                self.bump();
                Pattern {
                    kind: PatternKind::Float(tok.lexeme),
                    span: tok.span,
                }
            }
            TokenKind::StringLit => {
                self.bump();
                Pattern {
                    kind: PatternKind::Str(tok.lexeme),
                    span: tok.span,
                }
            }
            TokenKind::CharLit => {
                self.bump();
                Pattern {
                    kind: PatternKind::Char(tok.lexeme),
                    span: tok.span,
                }
            }
            TokenKind::KwTrue => {
                self.bump();
                Pattern {
                    kind: PatternKind::Bool(true),
                    span: tok.span,
                }
            }
            TokenKind::KwFalse => {
                self.bump();
                Pattern {
                    kind: PatternKind::Bool(false),
                    span: tok.span,
                }
            }
            TokenKind::LParen => {
                let start = self.bump().span;
                let mut elems = Vec::new();
                while !self.at(TokenKind::RParen) && !self.at(TokenKind::Eof) {
                    elems.push(self.parse_pattern());
                    if self.eat(TokenKind::Comma).is_none() {
                        break;
                    }
                }
                let end = self.expect(TokenKind::RParen, "`)`").span;
                Pattern {
                    kind: PatternKind::Tuple(elems),
                    span: start.merge(&end),
                }
            }
            _ => {
                self.error_here(format!(
                    "Expected pattern, found {:?} ({:?}).",
                    tok.kind, tok.lexeme
                ));
                Pattern {
                    kind: PatternKind::Error,
                    span: tok.span,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::parse_file;

    #[test]
    fn parses_nested_generics_and_right_shift() {
        let src = "pub fn f(x: Option<Ref<Vec<u8>>>) -> u64 { return 16 >> 2 }\n";
        let res = parse_file("t.faro", src);
        assert!(res.diagnostics.is_empty(), "{:?}", res.diagnostics);
        assert_eq!(res.file.items.len(), 1);
    }

    #[test]
    fn parses_named_args_inout_closures_and_contracts() {
        let src = r#"
pub fn debit(inout acc: Account, amount: u64) -> u64 ! LedgerErr
uses [Clock]
contract {
    require amount > 0
    ensure result == old(acc.balance) - amount
    onfail acc.balance == old(acc.balance)
} {
    let v = Account(id: 1, balance: amount)
    let f = |x| x + 1
    return f(v.balance)
}
"#;
        let res = parse_file("debit.faro", src);
        assert!(res.diagnostics.is_empty(), "{:?}", res.diagnostics);
        assert_eq!(res.file.items.len(), 1);
    }

    #[test]
    fn recovers_and_reports_multiple_errors_in_one_file() {
        let src = "pub fn a() { let = 1 }\npub fn b() { return 2 }\npub fn c() { let = 3 }\n";
        let res = parse_file("multi.faro", src);
        assert!(res.diagnostics.len() >= 2, "{:?}", res.diagnostics);
        assert_eq!(res.file.items.len(), 3);
    }

    #[test]
    fn terminates_cleanly_on_malformed_struct_enum_and_trait() {
        let src = "struct S { 123 }\nenum E { 456 }\ntrait T { 789 }\n";
        let res = parse_file("bad.faro", src);
        assert!(!res.diagnostics.is_empty());
        assert_eq!(res.file.items.len(), 3);
    }

    #[test]
    fn terminates_cleanly_on_malformed_contract_and_empty_tokens() {
        let src = "fn f() contract { let x = 1; return 2 } { return 0 }\n";
        let res = parse_file("contract_err.faro", src);
        assert!(!res.diagnostics.is_empty());
        assert_eq!(res.file.items.len(), 1);

        let (file, diags) = super::parse_tokens("empty.faro", vec![]);
        assert!(file.items.is_empty());
        assert!(diags.is_empty());
    }

    #[test]
    fn parses_all_top_level_items_and_statements() {
        let src = r#"
use std.io.{read, write}
mod sub { pub const N: usize = 4 }
const MAX: u64 = 100
static mut COUNTER: u64 = 0
type Id<T> = T
unique struct Handle { pub raw: u64, invariant raw > 0 }
view struct SliceView<'a> { ptr: u64 }
enum Color { Red, Rgb(u8, u8, u8) }
trait Show { fn show(self) -> str }
cap Log { fn log(msg: str) }
cap Io = [Log, Fs]
extern "C" { fn puts(s: str) -> i32 }
comptime { let x = 1 }
impl<T: Show + Clone> Show for Vec<T> uses [Log] {
    @inline(true)
    pub fn show(self) -> str {
        let mut sum = 0
        while sum < 10 invariant sum >= 0 decreases 10 - sum {
            sum = sum + 1
        }
        for inout item in [1, 2, 3] {
            if item > 1 { continue } else { break }
        }
        with { Log: inout logger } {
            let y = match sum {
                0 => fail "zero",
                1 => return "one",
                _ => "ok",
            }
            let z = unsafe { [0; 4] }
            let t = arr[0].await?
            let tup = (1, 2)
        }
        return "done"
    }
}
"#;
        let res = parse_file("full.faro", src);
        // `view struct SliceView<'a>` intentionally triggers E_RUSTISM_LIFETIME once
        assert_eq!(res.diagnostics.len(), 1, "{:?}", res.diagnostics);
        assert_eq!(res.diagnostics[0].code, "E_RUSTISM_LIFETIME");
        assert_eq!(res.file.items.len(), 14);
    }

    #[test]
    fn detects_all_rustism_hooks() {
        let src = r#"
async fn bad<'a>(x: &mut u64, y: &str, d: dyn Show, i: impl Show) -> u64 {
    let a = &x
    let b = &mut y
    let c = *a
    let v = Vec::<u8>.new()
    let dc = Vec::new()
    let s = Foo { x: 1, y: 2 }
    println!("hi")
    return (1 as u64)
}
"#;
        let res = parse_file("rustisms.faro", src);
        let codes: Vec<&str> = res.diagnostics.iter().map(|d| d.code.as_str()).collect();
        for expected in [
            "E_RUSTISM_ASYNC_FN",
            "E_RUSTISM_LIFETIME",
            "E_RUSTISM_REF_BORROW",
            "E_RUSTISM_DYN_IMPL_TRAIT",
            "E_RUSTISM_DEREF",
            "E_RUSTISM_TURBOFISH",
            "E_RUSTISM_DOUBLE_COLON",
            "E_RUSTISM_BRACE_STRUCT",
            "E_RUSTISM_MACRO",
            "E_RUSTISM_AS_CAST",
        ] {
            assert!(codes.contains(&expected), "missing {expected} in {codes:?}");
        }
    }

    #[test]
    fn verifies_operator_precedence_and_non_associativity() {
        use crate::ast::{BinaryOp, ExprKind, ItemKind, StmtKind};

        let src = "fn f() {\n    let x = 1 + 2 * 3\n    let y = a || b && c\n}\n";
        let res = parse_file("prec.faro", src);
        assert!(res.diagnostics.is_empty(), "{:?}", res.diagnostics);
        let ItemKind::Fn(f) = &res.file.items[0].kind else {
            panic!("expected fn item");
        };
        let StmtKind::Let { value: v1, .. } = &f.body.stmts[0].kind else {
            panic!("expected first let");
        };
        match &v1.kind {
            ExprKind::Binary {
                op: BinaryOp::Add,
                lhs,
                rhs,
            } => {
                assert!(matches!(&lhs.kind, ExprKind::Int(s) if s == "1"));
                match &rhs.kind {
                    ExprKind::Binary {
                        op: BinaryOp::Mul,
                        lhs: ml,
                        rhs: mr,
                    } => {
                        assert!(matches!(&ml.kind, ExprKind::Int(s) if s == "2"));
                        assert!(matches!(&mr.kind, ExprKind::Int(s) if s == "3"));
                    }
                    other => panic!("expected Mul rhs, got {other:?}"),
                }
            }
            other => panic!("expected Add, got {other:?}"),
        }

        let StmtKind::Let { value: v2, .. } = &f.body.stmts[1].kind else {
            panic!("expected second let");
        };
        match &v2.kind {
            ExprKind::Binary {
                op: BinaryOp::Or,
                lhs,
                rhs,
            } => {
                assert!(matches!(&lhs.kind, ExprKind::Ident(s) if s == "a"));
                match &rhs.kind {
                    ExprKind::Binary {
                        op: BinaryOp::And,
                        lhs: al,
                        rhs: ar,
                    } => {
                        assert!(matches!(&al.kind, ExprKind::Ident(s) if s == "b"));
                        assert!(matches!(&ar.kind, ExprKind::Ident(s) if s == "c"));
                    }
                    other => panic!("expected And rhs, got {other:?}"),
                }
            }
            other => panic!("expected Or, got {other:?}"),
        }

        let chained_cmp = parse_file("cmp.faro", "fn f() { let x = a < b < c }\n");
        assert!(
            !chained_cmp.diagnostics.is_empty(),
            "expected diagnostic for chained comparison"
        );

        let chained_range = parse_file("range.faro", "fn f() { let x = 0..1..2 }\n");
        assert!(
            !chained_range.diagnostics.is_empty(),
            "expected diagnostic for chained range"
        );
    }

    #[test]
    fn rejects_empty_generics_list() {
        let res = parse_file("empty_gen.faro", "fn f<>() {}\n");
        assert!(
            res.diagnostics.iter().any(|d| d.code == "E_SYNTAX"),
            "{:?}",
            res.diagnostics
        );
    }

    #[test]
    fn recovers_in_impl_without_swallowing_closing_brace() {
        let res = parse_file("impl_rec.faro", "impl Foo { pub } fn bar() {}\n");
        assert!(
            res.diagnostics.iter().any(|d| d.code == "E_SYNTAX"),
            "{:?}",
            res.diagnostics
        );
        assert_eq!(res.file.items.len(), 2);
    }

    #[test]
    fn rustism_negative_boundaries_produce_zero_diagnostics() {
        let src = "fn g() {\n    if Foo {}\n    while Foo {}\n    match Foo {}\n}\nfn f(x: dyn) {\n    let as = 1\n    let y = as + 1\n    let z = a & b\n}\n";
        let res = parse_file("neg.faro", src);
        assert!(res.diagnostics.is_empty(), "{:?}", res.diagnostics);
        assert_eq!(res.file.items.len(), 2);
    }
}
