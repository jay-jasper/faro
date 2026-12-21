#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RingErr {
    Full,
    Empty,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RingBuf {
    data: Vec<i64>,
    head: usize,
    len: usize,
    limit: usize,
}

impl RingBuf {
    fn check_invariants(&self) {
        debug_assert!(self.limit > 0);
        debug_assert_eq!(self.data.len(), self.limit);
        debug_assert!(self.head < self.limit);
        debug_assert!(self.len <= self.limit);
    }

    pub fn new(limit: usize) -> Self {
        debug_assert!(limit > 0, "ring buffer limit must be > 0");
        let buf = Self {
            data: vec![0i64; limit],
            head: 0,
            len: 0,
            limit,
        };
        buf.check_invariants();
        debug_assert!(buf.len() == 0 && buf.capacity() == limit);
        buf
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn capacity(&self) -> usize {
        self.limit
    }

    pub fn push(&mut self, val: i64) -> Result<(), RingErr> {
        self.check_invariants();
        let old_len = self.len;
        if self.len == self.limit {
            debug_assert_eq!(self.len, old_len);
            return Err(RingErr::Full);
        }
        let idx = (self.head + self.len) % self.limit;
        self.data[idx] = val;
        self.len += 1;
        self.check_invariants();
        debug_assert_eq!(self.len, old_len + 1);
        Ok(())
    }

    pub fn pop(&mut self) -> Result<i64, RingErr> {
        self.check_invariants();
        let old_len = self.len;
        if self.len == 0 {
            debug_assert_eq!(self.len, old_len);
            return Err(RingErr::Empty);
        }
        let val = self.data[self.head];
        self.head = (self.head + 1) % self.limit;
        self.len -= 1;
        self.check_invariants();
        debug_assert_eq!(self.len, old_len - 1);
        Ok(val)
    }
}
