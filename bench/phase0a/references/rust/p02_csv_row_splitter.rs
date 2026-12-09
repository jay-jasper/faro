#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CsvField<'a> {
    pub raw: &'a str,
    pub quoted: bool,
}

pub struct CsvCursor<'a> {
    line: &'a str,
    pos: usize,
    trailing_empty: bool,
}

impl<'a> CsvCursor<'a> {
    pub fn new(line: &'a str) -> Self {
        Self {
            line,
            pos: 0,
            trailing_empty: false,
        }
    }

    pub fn next_field(&mut self) -> Option<CsvField<'a>> {
        let bytes = self.line.as_bytes();
        let n = bytes.len();

        if self.pos >= n {
            if self.trailing_empty {
                self.trailing_empty = false;
                return Some(CsvField {
                    raw: &self.line[self.pos..self.pos],
                    quoted: false,
                });
            }
            return None;
        }

        if bytes[self.pos] == b'"' {
            self.pos += 1;
            let start = self.pos;
            while self.pos < n && bytes[self.pos] != b'"' {
                self.pos += 1;
            }
            let raw = &self.line[start..self.pos];
            if self.pos < n && bytes[self.pos] == b'"' {
                self.pos += 1;
            }
            if self.pos < n && bytes[self.pos] == b',' {
                self.pos += 1;
                if self.pos == n {
                    self.trailing_empty = true;
                }
            } else {
                self.pos = n;
            }
            return Some(CsvField { raw, quoted: true });
        }

        let start = self.pos;
        while self.pos < n && bytes[self.pos] != b',' {
            self.pos += 1;
        }
        let raw = &self.line[start..self.pos];
        if self.pos < n && bytes[self.pos] == b',' {
            self.pos += 1;
            if self.pos == n {
                self.trailing_empty = true;
            }
        }
        Some(CsvField { raw, quoted: false })
    }
}

#[allow(clippy::needless_lifetimes)]
pub fn first_two_fields<'a>(line: &'a str) -> (Option<CsvField<'a>>, Option<CsvField<'a>>) {
    let mut cur = CsvCursor::new(line);
    let first = cur.next_field();
    let second = cur.next_field();
    (first, second)
}
