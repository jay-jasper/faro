use solution::*;

#[test]
fn test_csv_empty_trailing_and_quoted_fields() {
    assert_eq!(csv_count_fields(""), Ok(0));
    assert_eq!(csv_nth_field("", 0), Ok(None));

    assert_eq!(csv_count_fields("a,"), Ok(2));
    assert_eq!(csv_nth_field("a,", 0), Ok(Some("a")));
    assert_eq!(csv_nth_field("a,", 1), Ok(Some("")));
    assert_eq!(csv_nth_field("a,", 2), Ok(None));

    let row = "\"a\"\"b\",plain,\"\"";
    assert_eq!(csv_count_fields(row), Ok(3));
    assert_eq!(csv_nth_field(row, 0), Ok(Some("a\"\"b")));
    assert_eq!(csv_nth_field(row, 1), Ok(Some("plain")));
    assert_eq!(csv_nth_field(row, 2), Ok(Some("")));
    assert_eq!(csv_nth_field(row, 3), Ok(None));
}

#[test]
fn test_csv_error_cases_including_late_malformed_field() {
    assert_eq!(csv_count_fields("\"unclosed"), Err(CsvErr::UnclosedQuote));
    assert_eq!(csv_count_fields("ab\"cd,e"), Err(CsvErr::UnexpectedQuote));
    assert_eq!(
        csv_count_fields("\"ok\"extra,next"),
        Err(CsvErr::UnexpectedQuote)
    );

    // Validating the full line must catch errors after target_idx.
    assert_eq!(csv_nth_field("first,\"bad", 0), Err(CsvErr::UnclosedQuote));
    assert_eq!(
        csv_nth_field("first,\"ok\"tail", 0),
        Err(CsvErr::UnexpectedQuote)
    );
}
