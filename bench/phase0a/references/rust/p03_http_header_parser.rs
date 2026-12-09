#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeaderErr {
    EmptyLine,
    MissingColon,
    EmptyName,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header<'a> {
    pub name: &'a str,
    pub value: &'a str,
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

#[allow(clippy::needless_lifetimes)]
pub fn parse_header_line<'a>(line: &'a str) -> Result<Header<'a>, HeaderErr> {
    let trimmed = trim_ws(line);
    if trimmed.is_empty() {
        return Err(HeaderErr::EmptyLine);
    }

    let colon_pos = trimmed
        .as_bytes()
        .iter()
        .position(|&b| b == b':')
        .ok_or(HeaderErr::MissingColon)?;

    let name = trim_ws(&trimmed[..colon_pos]);
    if name.is_empty() {
        return Err(HeaderErr::EmptyName);
    }
    let value = trim_ws(&trimmed[colon_pos + 1..]);

    Ok(Header { name, value })
}

#[allow(clippy::needless_lifetimes)]
pub fn find_header_value<'a>(block: &'a str, target_name: &str) -> Option<&'a str> {
    for line in block.split('\n') {
        if let Ok(h) = parse_header_line(line) {
            if h.name == target_name {
                return Some(h.value);
            }
        }
    }
    None
}
