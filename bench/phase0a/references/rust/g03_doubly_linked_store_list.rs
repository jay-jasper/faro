use crate::{Handle, Store};

#[derive(Debug, Clone, Copy)]
pub struct ListNode {
    pub value: i64,
    pub prev: Option<Handle<ListNode>>,
    pub next: Option<Handle<ListNode>>,
}

pub fn push_front(
    store: &mut Store<ListNode>,
    head: Option<Handle<ListNode>>,
    value: i64,
) -> Handle<ListNode> {
    let new_h = store.insert(ListNode {
        value,
        prev: None,
        next: head,
    });
    if let Some(h) = head {
        if let Some(node) = store.get_mut(h) {
            node.prev = Some(new_h);
        }
    }
    new_h
}

pub fn unlink(
    store: &mut Store<ListNode>,
    head: Option<Handle<ListNode>>,
    target: Handle<ListNode>,
) -> Option<Handle<ListNode>> {
    let Some(node) = store.remove(target) else {
        return head;
    };
    let prev_h = node.prev;
    let next_h = node.next;

    if let Some(p) = prev_h {
        if let Some(pn) = store.get_mut(p) {
            pn.next = next_h;
        }
    }
    if let Some(nx) = next_h {
        if let Some(nn) = store.get_mut(nx) {
            nn.prev = prev_h;
        }
    }

    if head == Some(target) {
        next_h
    } else {
        head
    }
}

pub fn list_len(store: &Store<ListNode>, head: Option<Handle<ListNode>>) -> usize {
    let mut count = 0;
    let mut cur = head;
    while let Some(h) = cur {
        match store.get(h) {
            Some(node) => {
                count += 1;
                cur = node.next;
            }
            None => cur = None,
        }
    }
    count
}
