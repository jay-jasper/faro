#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsonTokKind {
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Colon,
    Comma,
    Str,
    Number,
    Bool,
    Null,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsonErr {
    UnexpectedChar,
    UnterminatedString,
    InvalidLiteral,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JsonToken<'a> {
    pub kind: JsonTokKind,
    pub lexeme: &'a str,
}

pub struct JsonCursor<'a> {
    src: &'a str,
    pos: usize,
}

fn is_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r')
}

fn is_ident_cont(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

impl<'a> JsonCursor<'a> {
    pub fn new(src: &'a str) -> Self {
        Self { src, pos: 0 }
    }

    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Result<Option<JsonToken<'a>>, JsonErr> {
        let bytes = self.src.as_bytes();
        let n = bytes.len();

        while self.pos < n && is_ws(bytes[self.pos]) {
            self.pos += 1;
        }
        if self.pos >= n {
            return Ok(None);
        }

        let start = self.pos;
        let b = bytes[self.pos];

        let punct = match b {
            b'{' => Some(JsonTokKind::LBrace),
            b'}' => Some(JsonTokKind::RBrace),
            b'[' => Some(JsonTokKind::LBracket),
            b']' => Some(JsonTokKind::RBracket),
            b':' => Some(JsonTokKind::Colon),
            b',' => Some(JsonTokKind::Comma),
            _ => None,
        };
        if let Some(kind) = punct {
            self.pos += 1;
            return Ok(Some(JsonToken {
                kind,
                lexeme: &self.src[start..self.pos],
            }));
        }

        if b == b'"' {
            self.pos += 1;
            let inner_start = self.pos;
            while self.pos < n {
                let c = bytes[self.pos];
                if c == b'"' {
                    let inner = &self.src[inner_start..self.pos];
                    self.pos += 1;
                    return Ok(Some(JsonToken {
                        kind: JsonTokKind::Str,
                        lexeme: inner,
                    }));
                }
                if c == b'\\' {
                    self.pos += 1;
                    if self.pos >= n {
                        return Err(JsonErr::UnterminatedString);
                    }
                    self.pos += 1;
                } else {
                    self.pos += 1;
                }
            }
            return Err(JsonErr::UnterminatedString);
        }

        if b == b'-' || b.is_ascii_digit() {
            if b == b'-' {
                self.pos += 1;
                if self.pos >= n || !bytes[self.pos].is_ascii_digit() {
                    return Err(JsonErr::InvalidLiteral);
                }
            }
            while self.pos < n && bytes[self.pos].is_ascii_digit() {
                self.pos += 1;
            }
            if self.pos < n && bytes[self.pos] == b'.' {
                self.pos += 1;
                if self.pos >= n || !bytes[self.pos].is_ascii_digit() {
                    return Err(JsonErr::InvalidLiteral);
                }
                while self.pos < n && bytes[self.pos].is_ascii_digit() {
                    self.pos += 1;
                }
            }
            return Ok(Some(JsonToken {
                kind: JsonTokKind::Number,
                lexeme: &self.src[start..self.pos],
            }));
        }

        let kw = match b {
            b't' => Some(("true", JsonTokKind::Bool)),
            b'f' => Some(("false", JsonTokKind::Bool)),
            b'n' => Some(("null", JsonTokKind::Null)),
            _ => None,
        };
        if let Some((word, kind)) = kw {
            let end = start + word.len();
            if end <= n
                && &self.src.as_bytes()[start..end] == word.as_bytes()
                && (end == n || !is_ident_cont(bytes[end]))
            {
                self.pos = end;
                return Ok(Some(JsonToken {
                    kind,
                    lexeme: &self.src[start..self.pos],
                }));
            }
            return Err(JsonErr::InvalidLiteral);
        }

        Err(JsonErr::UnexpectedChar)
    }
}

#[allow(clippy::needless_lifetimes)]
pub fn scan_pair<'a>(
    input: &'a str,
) -> Result<(Option<JsonToken<'a>>, Option<JsonToken<'a>>), JsonErr> {
    let mut cur = JsonCursor::new(input);
    let first = cur.next()?;
    let sep = cur.next()?;
    if first.is_none() || sep.is_none() {
        return Ok((first, None));
    }
    let second = cur.next()?;
    Ok((first, second))
}
