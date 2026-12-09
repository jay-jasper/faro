#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KvToken<'a> {
    pub key: &'a str,
    pub value: &'a str,
}

pub struct KvLexer<'a> {
    src: &'a str,
    pos: usize,
}

fn is_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r')
}

impl<'a> KvLexer<'a> {
    pub fn new(src: &'a str) -> Self {
        Self { src, pos: 0 }
    }

    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Option<KvToken<'a>> {
        let bytes = self.src.as_bytes();
        let n = bytes.len();

        while self.pos < n {
            while self.pos < n && is_ws(bytes[self.pos]) {
                self.pos += 1;
            }
            if self.pos >= n {
                return None;
            }

            let seg_start = self.pos;
            let mut eq_pos = None;
            while self.pos < n && !is_ws(bytes[self.pos]) {
                if eq_pos.is_none() && bytes[self.pos] == b'=' {
                    eq_pos = Some(self.pos);
                }
                self.pos += 1;
            }
            let seg_end = self.pos;

            if let Some(eq) = eq_pos {
                if eq > seg_start {
                    return Some(KvToken {
                        key: &self.src[seg_start..eq],
                        value: &self.src[eq + 1..seg_end],
                    });
                }
            }
        }

        None
    }
}

#[allow(clippy::needless_lifetimes)]
pub fn first_and_last_tokens<'a>(input: &'a str) -> (Option<KvToken<'a>>, Option<KvToken<'a>>) {
    let mut lx = KvLexer::new(input);
    let first = lx.next();
    let mut last = first;
    while let Some(tok) = lx.next() {
        last = Some(tok);
    }
    (first, last)
}
