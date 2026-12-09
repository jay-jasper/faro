use std::collections::HashSet;

use crate::{Handle, Store};

#[derive(Debug, Clone)]
pub struct TaskNode {
    pub id: u64,
    pub done: bool,
    pub deps: Vec<Handle<TaskNode>>,
}

fn all_deps_done(store: &Store<TaskNode>, deps: &[Handle<TaskNode>]) -> bool {
    deps.iter().all(|&d| store.get(d).is_some_and(|dn| dn.done))
}

pub fn add_task(store: &mut Store<TaskNode>, id: u64) -> Handle<TaskNode> {
    store.insert(TaskNode {
        id,
        done: false,
        deps: Vec::new(),
    })
}

pub fn add_dep(store: &mut Store<TaskNode>, task: Handle<TaskNode>, dep: Handle<TaskNode>) -> bool {
    if task == dep || !store.contains(task) || !store.contains(dep) {
        return false;
    }

    let mut stack = vec![dep];
    let mut visited = HashSet::new();

    while let Some(cur) = stack.pop() {
        if cur == task {
            return false;
        }
        if visited.insert(cur) {
            if let Some(node) = store.get(cur) {
                stack.extend_from_slice(&node.deps);
            }
        }
    }

    if let Some(t) = store.get_mut(task) {
        if !t.deps.contains(&dep) {
            t.deps.push(dep);
        }
        true
    } else {
        false
    }
}

pub fn ready_count(store: &Store<TaskNode>) -> usize {
    let mut count = 0;
    for h in store.handles() {
        if let Some(node) = store.get(h) {
            if !node.done && all_deps_done(store, &node.deps) {
                count += 1;
            }
        }
    }
    count
}

pub fn mark_done(store: &mut Store<TaskNode>, task: Handle<TaskNode>) -> bool {
    let ready = match store.get(task) {
        Some(node) => all_deps_done(store, &node.deps),
        None => return false,
    };
    if !ready {
        return false;
    }
    if let Some(node) = store.get_mut(task) {
        node.done = true;
        true
    } else {
        false
    }
}
