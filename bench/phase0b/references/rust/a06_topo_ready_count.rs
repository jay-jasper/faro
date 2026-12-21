use std::cmp::Reverse;
use std::collections::BinaryHeap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DagErr {
    OutOfRange,
    CycleDetected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Edge {
    pub from: usize,
    pub to: usize,
}

pub fn topo_sort(node_count: usize, edges: &[Edge]) -> Result<Vec<usize>, DagErr> {
    let mut in_deg = vec![0usize; node_count];
    let mut adj = vec![Vec::new(); node_count];

    for &e in edges {
        if e.from >= node_count || e.to >= node_count {
            return Err(DagErr::OutOfRange);
        }
        in_deg[e.to] += 1;
        adj[e.from].push(e.to);
    }

    let mut ready = BinaryHeap::new();
    for (u, &deg) in in_deg.iter().enumerate() {
        if deg == 0 {
            ready.push(Reverse(u));
        }
    }

    let mut order = Vec::with_capacity(node_count);
    while let Some(Reverse(u)) = ready.pop() {
        order.push(u);
        for &v in &adj[u] {
            in_deg[v] -= 1;
            if in_deg[v] == 0 {
                ready.push(Reverse(v));
            }
        }
    }

    if order.len() < node_count {
        return Err(DagErr::CycleDetected);
    }

    Ok(order)
}
