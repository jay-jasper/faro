use solution::*;

#[test]
fn test_ring_buf_fifo_wraparound_and_len() {
    let mut rb = RingBuf::new(3);
    assert_eq!(rb.capacity(), 3);
    assert_eq!(rb.len(), 0);

    assert_eq!(rb.push(10), Ok(()));
    assert_eq!(rb.push(20), Ok(()));
    assert_eq!(rb.len(), 2);
    assert_eq!(rb.pop(), Ok(10));
    assert_eq!(rb.len(), 1);

    assert_eq!(rb.push(30), Ok(()));
    assert_eq!(rb.push(40), Ok(()));
    assert_eq!(rb.len(), 3);

    assert_eq!(rb.pop(), Ok(20));
    assert_eq!(rb.pop(), Ok(30));
    assert_eq!(rb.pop(), Ok(40));
    assert_eq!(rb.len(), 0);
}

#[test]
fn test_ring_buf_full_and_empty_errors_preserve_state() {
    let mut rb = RingBuf::new(2);
    assert_eq!(rb.pop(), Err(RingErr::Empty));
    assert_eq!(rb.len(), 0);

    assert_eq!(rb.push(1), Ok(()));
    assert_eq!(rb.push(2), Ok(()));
    assert_eq!(rb.push(3), Err(RingErr::Full));
    assert_eq!(rb.len(), 2);

    assert_eq!(rb.pop(), Ok(1));
    assert_eq!(rb.pop(), Ok(2));
    assert_eq!(rb.pop(), Err(RingErr::Empty));
    assert_eq!(rb.len(), 0);
}
