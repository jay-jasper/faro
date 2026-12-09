use crate::{Handle, Store};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Edge {
    pub to: Handle<GraphNode>,
    pub weight: u64,
}

#[derive(Debug, Clone)]
pub struct GraphNode {
    pub label: u64,
    pub edges: Vec<Edge>,
}

pub fn add_node(store: &mut Store<GraphNode>, label: u64) -> Handle<GraphNode> {
    store.insert(GraphNode {
        label,
        edges: Vec::new(),
    })
}

pub fn add_edge(
    store: &mut Store<GraphNode>,
    from: Handle<GraphNode>,
    to: Handle<GraphNode>,
    weight: u64,
) -> bool {
    if !store.contains(from) || !store.contains(to) {
        return false;
    }
    if let Some(node) = store.get_mut(from) {
        node.edges.push(Edge { to, weight });
        true
    } else {
        false
    }
}

pub fn total_neighbor_weight(store: &Store<GraphNode>, h: Handle<GraphNode>) -> u64 {
    match store.get(h) {
        Some(node) => node.edges.iter().map(|e| e.weight).sum(),
        None => 0,
    }
}

pub fn has_outgoing(store: &Store<GraphNode>, h: Handle<GraphNode>) -> bool {
    store.get(h).is_some_and(|node| !node.edges.is_empty())
}
