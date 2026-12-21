use core::mem::size_of;
use core::ptr::{addr_of, addr_of_mut, read_volatile, write_volatile};

/// Memory-mapped DMA descriptor ring register block.
#[repr(C)]
pub struct DmaRingRegs {
    pub ring_base: u32,
    pub ring_len: u32,
    pub tail: u32,
    pub head: u32,
}

const _: () = assert!(size_of::<DmaRingRegs>() == 16);

/// Errors returned by DMA descriptor ring operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DmaErr {
    RingFull,
    InvalidCap,
}

/// Exclusive owner of a mapped DMA transmit descriptor ring.
pub struct DmaTxRing {
    regs: *mut DmaRingRegs,
    limit: u32,
    next_tail: u32,
}

impl DmaTxRing {
    /// Validates `limit >= 2` and initializes the DMA ring registers at `base_addr`.
    pub fn init(base_addr: usize, ring_addr: u32, limit: u32) -> Result<Self, DmaErr> {
        if limit < 2 {
            return Err(DmaErr::InvalidCap);
        }
        let regs = base_addr as *mut DmaRingRegs;
        // SAFETY: `regs` points to a valid `DmaRingRegs` block mapped for MMIO/RAM access.
        unsafe {
            write_volatile(addr_of_mut!((*regs).ring_base), ring_addr);
            write_volatile(addr_of_mut!((*regs).ring_len), limit);
            write_volatile(addr_of_mut!((*regs).tail), 0);
        }
        Ok(Self {
            regs,
            limit,
            next_tail: 0,
        })
    }

    /// Advances the software tail doorbell if the ring is not full, returning the new tail index.
    pub fn submit_one(&mut self) -> Result<u32, DmaErr> {
        // SAFETY: `self.regs` points to a valid `DmaRingRegs` block mapped for MMIO/RAM access.
        let hw_head = unsafe { read_volatile(addr_of!((*self.regs).head)) };
        let candidate = self.next_tail.wrapping_add(1) % self.limit;
        if candidate == hw_head {
            return Err(DmaErr::RingFull);
        }
        // SAFETY: `self.regs` points to a valid `DmaRingRegs` block mapped for MMIO/RAM access.
        unsafe {
            write_volatile(addr_of_mut!((*self.regs).tail), candidate);
        }
        self.next_tail = candidate;
        Ok(candidate)
    }

    /// Consumes and releases the exclusive DMA ring handle.
    pub fn discard(self) {}
}
