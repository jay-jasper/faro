#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BalanceReport {
    pub balanced: bool,
    pub max_depth: usize,
}

fn matching_opener(closer: u8) -> u8 {
    match closer {
        b')' => b'(',
        b']' => b'[',
        _ => b'{',
    }
}

pub fn check_brackets(input: &str) -> BalanceReport {
    let mut stack = Vec::new();
    let mut max_depth: usize = 0;

    for &b in input.as_bytes() {
        match b {
            b'(' | b'[' | b'{' => {
                stack.push(b);
                if stack.len() > max_depth {
                    max_depth = stack.len();
                }
            }
            b')' | b']' | b'}' => {
                let expected = matching_opener(b);
                if stack.pop() != Some(expected) {
                    return BalanceReport {
                        balanced: false,
                        max_depth,
                    };
                }
            }
            _ => {}
        }
    }

    BalanceReport {
        balanced: stack.is_empty(),
        max_depth,
    }
}
