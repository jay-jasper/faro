#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HttpLineErr {
    Empty,
    BadVersion,
    BadStatusCode,
    MissingReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatusLine<'a> {
    pub minor_ver: u8,
    pub code: u16,
    pub reason: &'a str,
}

fn is_ascii_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r')
}

fn trim_ascii_ws(s: &str) -> &str {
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

pub fn parse_status_line<'a>(line: &'a str) -> Result<StatusLine<'a>, HttpLineErr> {
    let trimmed = trim_ascii_ws(line);
    if trimmed.is_empty() {
        return Err(HttpLineErr::Empty);
    }

    let minor_ver = if trimmed.starts_with("HTTP/1.0 ") {
        0
    } else if trimmed.starts_with("HTTP/1.1 ") {
        1
    } else {
        return Err(HttpLineErr::BadVersion);
    };

    let bytes = trimmed.as_bytes();
    if bytes.len() < 12 {
        return Err(HttpLineErr::BadStatusCode);
    }

    let mut code: u16 = 0;
    for &b in &bytes[9..12] {
        if !b.is_ascii_digit() {
            return Err(HttpLineErr::BadStatusCode);
        }
        code = code * 10 + u16::from(b - b'0');
    }

    if !(100..=599).contains(&code) {
        return Err(HttpLineErr::BadStatusCode);
    }
    if bytes.len() == 12 {
        return Err(HttpLineErr::MissingReason);
    }
    if bytes[12] != b' ' {
        return Err(HttpLineErr::BadStatusCode);
    }

    let reason = trim_ascii_ws(&trimmed[13..]);
    if reason.is_empty() {
        return Err(HttpLineErr::MissingReason);
    }

    Ok(StatusLine {
        minor_ver,
        code,
        reason,
    })
}
