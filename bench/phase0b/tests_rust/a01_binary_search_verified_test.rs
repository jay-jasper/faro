use solution::*;

#[test]
fn test_binary_search_finds_elements_and_boundaries() {
    let xs = [-10, -3, 0, 4, 12, 42];

    assert_eq!(binary_search(&xs, -10), Some(0));
    assert_eq!(binary_search(&xs, 0), Some(2));
    assert_eq!(binary_search(&xs, 4), Some(3));
    assert_eq!(binary_search(&xs, 42), Some(5));
    assert_eq!(binary_search(&xs, -100), None);
    assert_eq!(binary_search(&xs, 5), None);
    assert_eq!(binary_search(&xs, 99), None);
}

#[test]
fn test_binary_search_empty_singleton_and_duplicates() {
    let empty: [i64; 0] = [];
    assert_eq!(binary_search(&empty, 1), None);

    let single = [7];
    assert_eq!(binary_search(&single, 7), Some(0));
    assert_eq!(binary_search(&single, 6), None);
    assert_eq!(binary_search(&single, 8), None);

    let dups = [2, 5, 5, 5, 9];
    let found = binary_search(&dups, 5);
    assert!(matches!(found, Some(idx) if dups[idx] == 5));
    assert_eq!(binary_search(&dups, 3), None);
}
