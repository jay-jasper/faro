use solution::*;

#[test]
fn test_intervals_overlap_touching_contained_and_disjoint() {
    assert!(intervals_overlap(
        Interval { start: 0, end: 5 },
        Interval { start: 4, end: 10 }
    ));
    assert!(intervals_overlap(
        Interval { start: 2, end: 8 },
        Interval { start: 4, end: 6 }
    ));
    assert!(!intervals_overlap(
        Interval { start: 0, end: 5 },
        Interval { start: 5, end: 10 }
    ));
    assert!(!intervals_overlap(
        Interval { start: 10, end: 12 },
        Interval { start: 0, end: 5 }
    ));
}

#[test]
fn test_merge_sorted_intervals_merges_touching_overlapping_and_nested() {
    assert!(merge_sorted_intervals(&[]).is_empty());

    let xs = [
        Interval { start: 1, end: 3 },
        Interval { start: 2, end: 6 },
        Interval { start: 4, end: 5 },
        Interval { start: 6, end: 8 },
        Interval { start: 10, end: 12 },
        Interval { start: 15, end: 15 },
    ];

    let merged = merge_sorted_intervals(&xs);
    assert_eq!(
        merged,
        vec![
            Interval { start: 1, end: 8 },
            Interval { start: 10, end: 12 },
            Interval { start: 15, end: 15 },
        ]
    );
}
