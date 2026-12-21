use core::mem::size_of;
use core::ptr::{addr_of, addr_of_mut, read_volatile, write_volatile};

/// Memory-mapped hardware timer register block.
#[repr(C)]
pub struct TimerRegs {
    pub ctrl: u32,
    pub count: u32,
    pub compare: u32,
    pub status: u32,
}

const _: () = assert!(size_of::<TimerRegs>() == 16);

/// Exclusive owner of a mapped hardware timer register block.
pub struct TimerDev {
    regs: *mut TimerRegs,
}

impl TimerDev {
    /// Maps a `TimerRegs` register block at `base_addr`.
    pub fn map_at(base_addr: usize) -> Self {
        Self {
            regs: base_addr as *mut TimerRegs,
        }
    }

    /// Arms a one-shot compare deadline `ticks` ahead of the current counter.
    pub fn arm_oneshot(&mut self, ticks: u32) {
        // SAFETY: `self.regs` points to a valid `TimerRegs` block mapped for MMIO/RAM access.
        unsafe {
            let now = read_volatile(addr_of!((*self.regs).count));
            let deadline = now.wrapping_add(ticks);
            write_volatile(addr_of_mut!((*self.regs).compare), deadline);
            write_volatile(addr_of_mut!((*self.regs).status), 1);
            write_volatile(addr_of_mut!((*self.regs).ctrl), 1);
        }
    }

    /// Polls the compare-match flag and writes 1 to clear it if expired.
    pub fn poll_expired(&mut self) -> bool {
        // SAFETY: `self.regs` points to a valid `TimerRegs` block mapped for MMIO/RAM access.
        unsafe {
            let st = read_volatile(addr_of!((*self.regs).status));
            if (st & 1) != 0 {
                write_volatile(addr_of_mut!((*self.regs).status), 1);
                return true;
            }
            false
        }
    }

    /// Consumes and releases the exclusive timer handle.
    pub fn discard(self) {}
}
