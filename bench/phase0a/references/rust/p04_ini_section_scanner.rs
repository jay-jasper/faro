#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IniEntry<'a> {
    pub section: &'a str,
    pub key: &'a str,
    pub value: &'a str,
}

pub struct IniScanner<'a> {
    src: &'a str,
    pos: usize,
    section: &'a str,
}

fn is_ascii_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r')
}

fn trim_ws(s: &str) -> &str {
    let bytes = s.as_bytes();
    let mut start = 0;
    let mut end = bytes.len();
    while start < end && is_ascii_ws(bytes[start]) {
        start += 1;
    }
    while end > start && is_ascii_ws(bytes[end - 1]) {
        end -= 1;
    }
    &s[start..end]
}

impl<'a> IniScanner<'a> {
    pub fn new(src: &'a str) -> Self {
        Self {
            src,
            pos: 0,
            section: &src[0..0],
        }
    }

    pub fn next_entry(&mut self) -> Option<IniEntry<'a>> {
        let bytes = self.src.as_bytes();
        let n = bytes.len();

        while self.pos < n {
            let line_start = self.pos;
            while self.pos < n && bytes[self.pos] != b'\n' {
                self.pos += 1;
            }
            let line_end = self.pos;
            if self.pos < n && bytes[self.pos] == b'\n' {
                self.pos += 1;
            }

            let trimmed = trim_ws(&self.src[line_start..line_end]);
            let tbytes = trimmed.as_bytes();
            if tbytes.is_empty() {
                continue;
            }

            let first_b = tbytes[0];
            if first_b == b'#' || first_b == b';' {
                continue;
            }

            let tlen = tbytes.len();
            if tlen >= 2 && first_b == b'[' && tbytes[tlen - 1] == b']' {
                self.section = trim_ws(&trimmed[1..tlen - 1]);
                continue;
            }

            if let Some(eq_pos) = tbytes.iter().position(|&b| b == b'=') {
                let key = trim_ws(&trimmed[..eq_pos]);
                if !key.is_empty() {
                    let value = trim_ws(&trimmed[eq_pos + 1..]);
                    return Some(IniEntry {
                        section: self.section,
                        key,
                        value,
                    });
                }
            }
        }

        None
    }
}

#[allow(clippy::needless_lifetimes)]
pub fn first_and_last_entry<'a>(src: &'a str) -> (Option<IniEntry<'a>>, Option<IniEntry<'a>>) {
    let mut sc = IniScanner::new(src);
    let first = sc.next_entry();
    let mut last = first;
    while let Some(entry) = sc.next_entry() {
        last = Some(entry);
    }
    (first, last)
}
