use solution::*;

#[test]
fn test_topo_sort_deterministic_smallest_index_and_empty() {
    assert_eq!(topo_sort(0, &[]), Ok(Vec::new()));
    assert_eq!(topo_sort(3, &[]), Ok(vec![0, 1, 2]));

    let edges = [
        Edge { from: 2, to: 1 },
        Edge { from: 2, to: 1 },
        Edge { from: 0, to: 3 },
        Edge { from: 1, to: 3 },
    ];
    assert_eq!(topo_sort(4, &edges), Ok(vec![0, 2, 1, 3]));
}

#[test]
fn test_topo_sort_detects_out_of_range_and_cycles() {
    let bad_range = [Edge { from: 0, to: 2 }];
    assert_eq!(topo_sort(2, &bad_range), Err(DagErr::OutOfRange));

    let self_loop = [Edge { from: 1, to: 1 }];
    assert_eq!(topo_sort(2, &self_loop), Err(DagErr::CycleDetected));

    let cycle = [
        Edge { from: 0, to: 1 },
        Edge { from: 1, to: 2 },
        Edge { from: 2, to: 0 },
    ];
    assert_eq!(topo_sort(3, &cycle), Err(DagErr::CycleDetected));
}
