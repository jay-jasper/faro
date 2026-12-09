use crate::{Handle, Store};

#[derive(Debug, Clone)]
pub struct TreeNode {
    pub value: u64,
    pub parent: Option<Handle<TreeNode>>,
    pub children: Vec<Handle<TreeNode>>,
}

pub fn create_root(store: &mut Store<TreeNode>, value: u64) -> Handle<TreeNode> {
    store.insert(TreeNode {
        value,
        parent: None,
        children: Vec::new(),
    })
}

pub fn add_child(
    store: &mut Store<TreeNode>,
    parent: Handle<TreeNode>,
    value: u64,
) -> Option<Handle<TreeNode>> {
    if !store.contains(parent) {
        return None;
    }
    let child = store.insert(TreeNode {
        value,
        parent: Some(parent),
        children: Vec::new(),
    });
    if let Some(p) = store.get_mut(parent) {
        p.children.push(child);
    }
    Some(child)
}

pub fn reparent(
    store: &mut Store<TreeNode>,
    node: Handle<TreeNode>,
    new_parent: Handle<TreeNode>,
) -> bool {
    if node == new_parent || !store.contains(node) || !store.contains(new_parent) {
        return false;
    }

    let mut cur = Some(new_parent);
    while let Some(h) = cur {
        if h == node {
            return false;
        }
        cur = store.get(h).and_then(|n| n.parent);
    }

    let old_parent = match store.get(node) {
        Some(n) => n.parent,
        None => return false,
    };

    if let Some(op) = old_parent {
        if let Some(p) = store.get_mut(op) {
            if let Some(idx) = p.children.iter().position(|&c| c == node) {
                p.children.remove(idx);
            }
        }
    }

    if let Some(n) = store.get_mut(node) {
        n.parent = Some(new_parent);
    } else {
        return false;
    }

    if let Some(np) = store.get_mut(new_parent) {
        np.children.push(node);
        true
    } else {
        false
    }
}

pub fn depth_to_root(store: &Store<TreeNode>, node: Handle<TreeNode>) -> Option<usize> {
    let mut depth = 0;
    let mut cur = node;
    loop {
        let parent = store.get(cur)?.parent;
        match parent {
            Some(p) => {
                depth += 1;
                cur = p;
            }
            None => return Some(depth),
        }
    }
}
