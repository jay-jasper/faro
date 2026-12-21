use solution::*;

#[test]
fn test_check_brackets_empty_valid_and_nested_depth() {
    assert_eq!(
        check_brackets(""),
        BalanceReport {
            balanced: true,
            max_depth: 0
        }
    );
    assert_eq!(
        check_brackets("abc + 123"),
        BalanceReport {
            balanced: true,
            max_depth: 0
        }
    );
    assert_eq!(
        check_brackets("([{}])"),
        BalanceReport {
            balanced: true,
            max_depth: 3
        }
    );
    assert_eq!(
        check_brackets("a(b[c]d){e(f)}"),
        BalanceReport {
            balanced: true,
            max_depth: 2
        }
    );
}

#[test]
fn test_check_brackets_unbalanced_cases_and_max_depth() {
    assert_eq!(
        check_brackets(")"),
        BalanceReport {
            balanced: false,
            max_depth: 0
        }
    );
    assert_eq!(
        check_brackets("((]"),
        BalanceReport {
            balanced: false,
            max_depth: 2
        }
    );
    assert_eq!(
        check_brackets("{[()]"),
        BalanceReport {
            balanced: false,
            max_depth: 3
        }
    );
    assert_eq!(
        check_brackets("()("),
        BalanceReport {
            balanced: false,
            max_depth: 1
        }
    );
}
