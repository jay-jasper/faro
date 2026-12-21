pub fn binary_search(xs: &[i64], target: i64) -> Option<usize> {
    debug_assert!(
        xs.windows(2).all(|w| w[0] <= w[1]),
        "xs must be sorted in non-decreasing order"
    );

    let mut lo: usize = 0;
    let mut hi: usize = xs.len();
    let mut result: Option<usize> = None;

    while lo < hi {
        debug_assert!(lo <= hi && hi <= xs.len());
        debug_assert!(xs[..lo].iter().all(|&x| x < target));
        debug_assert!(xs[hi..].iter().all(|&x| x > target));

        let mid = lo + (hi - lo) / 2;
        let v = xs[mid];
        if v == target {
            result = Some(mid);
            break;
        }
        if v < target {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }

    debug_assert!(match result {
        Some(i) => i < xs.len() && xs[i] == target,
        None => xs.iter().all(|&x| x != target),
    });

    result
}
