#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CsvErr {
    UnclosedQuote,
    UnexpectedQuote,
}

fn scan_csv<'a>(
    line: &'a str,
    target_idx: usize,
    want_field: bool,
) -> Result<(usize, Option<&'a str>), CsvErr> {
    let bytes = line.as_bytes();
    let n = bytes.len();
    if n == 0 {
        return Ok((0, None));
    }

    let mut pos: usize = 0;
    let mut count: usize = 0;
    let mut found: Option<&'a str> = None;
    let mut expect_field = true;

    while expect_field {
        expect_field = false;
        let field_idx = count;
        count += 1;

        if pos < n && bytes[pos] == b'"' {
            pos += 1;
            let start = pos;
            let mut closed = false;
            while pos < n && !closed {
                if bytes[pos] == b'"' {
                    if pos + 1 < n && bytes[pos + 1] == b'"' {
                        pos += 2;
                    } else {
                        if want_field && field_idx == target_idx {
                            found = Some(&line[start..pos]);
                        }
                        pos += 1;
                        closed = true;
                    }
                } else {
                    pos += 1;
                }
            }
            if !closed {
                return Err(CsvErr::UnclosedQuote);
            }
            if pos < n {
                if bytes[pos] == b',' {
                    pos += 1;
                    expect_field = true;
                } else {
                    return Err(CsvErr::UnexpectedQuote);
                }
            }
        } else {
            let start = pos;
            while pos < n && bytes[pos] != b',' {
                if bytes[pos] == b'"' {
                    return Err(CsvErr::UnexpectedQuote);
                }
                pos += 1;
            }
            if want_field && field_idx == target_idx {
                found = Some(&line[start..pos]);
            }
            if pos < n && bytes[pos] == b',' {
                pos += 1;
                expect_field = true;
            }
        }
    }

    Ok((count, found))
}

pub fn csv_count_fields(line: &str) -> Result<usize, CsvErr> {
    let (count, _) = scan_csv(line, 0, false)?;
    Ok(count)
}

pub fn csv_nth_field<'a>(line: &'a str, target_idx: usize) -> Result<Option<&'a str>, CsvErr> {
    let (_, field) = scan_csv(line, target_idx, true)?;
    Ok(field)
}
