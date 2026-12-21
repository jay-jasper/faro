use solution::*;

#[test]
fn test_parse_status_line_valid_versions_and_trimming() {
    let sl1 = parse_status_line("  HTTP/1.1 200 OK\r\n").expect("valid HTTP/1.1 status line");
    assert_eq!(sl1.minor_ver, 1);
    assert_eq!(sl1.code, 200);
    assert_eq!(sl1.reason, "OK");

    let sl0 = parse_status_line("\tHTTP/1.0 404   Not Found  ").expect("valid HTTP/1.0 status line");
    assert_eq!(sl0.minor_ver, 0);
    assert_eq!(sl0.code, 404);
    assert_eq!(sl0.reason, "Not Found");

    let sl_min = parse_status_line("HTTP/1.1 100 Continue").expect("lower bound status code");
    assert_eq!(sl_min.code, 100);
    let sl_max = parse_status_line("HTTP/1.0 599 Network Timeout").expect("upper bound status code");
    assert_eq!(sl_max.code, 599);
}

#[test]
fn test_parse_status_line_rejects_invalid_inputs() {
    assert_eq!(parse_status_line("  \t\r\n "), Err(HttpLineErr::Empty));
    assert_eq!(
        parse_status_line("HTTP/2.0 200 OK"),
        Err(HttpLineErr::BadVersion)
    );
    assert_eq!(
        parse_status_line("HTTP/1.1 99 OK"),
        Err(HttpLineErr::BadStatusCode)
    );
    assert_eq!(
        parse_status_line("HTTP/1.1 600 Too High"),
        Err(HttpLineErr::BadStatusCode)
    );
    assert_eq!(
        parse_status_line("HTTP/1.1 200X OK"),
        Err(HttpLineErr::BadStatusCode)
    );
    assert_eq!(
        parse_status_line("HTTP/1.1 204   "),
        Err(HttpLineErr::MissingReason)
    );
    assert_eq!(
        parse_status_line("HTTP/1.1 204"),
        Err(HttpLineErr::MissingReason)
    );
    assert_eq!(
        parse_status_line("HTTP/1.1 20"),
        Err(HttpLineErr::BadStatusCode)
    );
}
