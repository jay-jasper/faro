use crate::{Handle, Store};

#[derive(Debug, Clone)]
pub struct SceneNode {
    pub id: u64,
    pub local_x: i64,
    pub parent: Option<Handle<SceneNode>>,
    pub children: Vec<Handle<SceneNode>>,
}

pub fn spawn_entity(store: &mut Store<SceneNode>, id: u64, local_x: i64) -> Handle<SceneNode> {
    store.insert(SceneNode {
        id,
        local_x,
        parent: None,
        children: Vec::new(),
    })
}

pub fn attach_child(
    store: &mut Store<SceneNode>,
    parent: Handle<SceneNode>,
    child: Handle<SceneNode>,
) -> bool {
    if parent == child || !store.contains(parent) || !store.contains(child) {
        return false;
    }

    let mut cur = Some(parent);
    while let Some(h) = cur {
        if h == child {
            return false;
        }
        cur = store.get(h).and_then(|n| n.parent);
    }

    let old_parent = match store.get(child) {
        Some(c) => c.parent,
        None => return false,
    };

    if let Some(op) = old_parent {
        if let Some(p) = store.get_mut(op) {
            if let Some(idx) = p.children.iter().position(|&c| c == child) {
                p.children.remove(idx);
            }
        }
    }

    if let Some(c) = store.get_mut(child) {
        c.parent = Some(parent);
    } else {
        return false;
    }

    if let Some(p) = store.get_mut(parent) {
        p.children.push(child);
        true
    } else {
        false
    }
}

pub fn translate_node(store: &mut Store<SceneNode>, node: Handle<SceneNode>, dx: i64) -> bool {
    if let Some(n) = store.get_mut(node) {
        n.local_x += dx;
        true
    } else {
        false
    }
}

pub fn world_x(store: &Store<SceneNode>, node: Handle<SceneNode>) -> Option<i64> {
    if !store.contains(node) {
        return None;
    }
    let mut total = 0_i64;
    let mut cur = Some(node);
    while let Some(h) = cur {
        match store.get(h) {
            Some(n) => {
                total += n.local_x;
                cur = n.parent;
            }
            None => cur = None,
        }
    }
    Some(total)
}
