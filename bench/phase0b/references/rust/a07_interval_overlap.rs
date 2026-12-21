#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Interval {
    pub start: i64,
    pub end: i64,
}

pub fn intervals_overlap(a: Interval, b: Interval) -> bool {
    debug_assert!(a.start <= a.end && b.start <= b.end);
    let result = a.start < b.end && b.start < a.end;
    debug_assert_eq!(result, a.start < b.end && b.start < a.end);
    result
}

pub fn merge_sorted_intervals(xs: &[Interval]) -> Vec<Interval> {
    debug_assert!(xs.iter().all(|iv| iv.start <= iv.end));
    debug_assert!(xs.windows(2).all(|w| w[0].start <= w[1].start));

    let mut out = Vec::new();
    let Some((&first, rest)) = xs.split_first() else {
        return out;
    };

    let mut cur = first;
    for &next in rest {
        if cur.end >= next.start {
            if next.end > cur.end {
                cur.end = next.end;
            }
        } else {
            out.push(cur);
            cur = next;
        }
    }
    out.push(cur);

    debug_assert!(out.len() <= xs.len());
    out
}
