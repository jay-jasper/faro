use core::mem::size_of;
use core::ptr::{addr_of, addr_of_mut, read_volatile, write_volatile};

/// Memory-mapped 32-line interrupt controller register block.
#[repr(C)]
pub struct IrqRegs {
    pub pending: u32,
    pub enable: u32,
    pub ack: u32,
}

const _: () = assert!(size_of::<IrqRegs>() == 12);

/// Exclusive owner of a mapped interrupt controller register block.
pub struct IrqCtrl {
    regs: *mut IrqRegs,
}

impl IrqCtrl {
    /// Maps an `IrqRegs` register block at `base_addr`.
    pub fn map_at(base_addr: usize) -> Self {
        Self {
            regs: base_addr as *mut IrqRegs,
        }
    }

    /// Enables interrupt line `irq` if `irq < 32`.
    pub fn unmask(&mut self, irq: u8) {
        if irq < 32 {
            // SAFETY: `self.regs` points to a valid `IrqRegs` block mapped for MMIO/RAM access.
            unsafe {
                let cur = read_volatile(addr_of!((*self.regs).enable));
                write_volatile(addr_of_mut!((*self.regs).enable), cur | (1u32 << irq));
            }
        }
    }

    /// Disables interrupt line `irq` if `irq < 32`.
    pub fn mask(&mut self, irq: u8) {
        if irq < 32 {
            // SAFETY: `self.regs` points to a valid `IrqRegs` block mapped for MMIO/RAM access.
            unsafe {
                let cur = read_volatile(addr_of!((*self.regs).enable));
                write_volatile(addr_of_mut!((*self.regs).enable), cur & !(1u32 << irq));
            }
        }
    }

    /// Acknowledges and returns the lowest-numbered pending and enabled IRQ line, if any.
    pub fn ack_highest_pending(&mut self) -> Option<u8> {
        // SAFETY: `self.regs` points to a valid `IrqRegs` block mapped for MMIO/RAM access.
        unsafe {
            let pend = read_volatile(addr_of!((*self.regs).pending));
            let en = read_volatile(addr_of!((*self.regs).enable));
            let active = pend & en;
            if active == 0 {
                return None;
            }
            let bit = active.trailing_zeros();
            write_volatile(addr_of_mut!((*self.regs).ack), 1u32 << bit);
            Some(bit as u8)
        }
    }

    /// Consumes and releases the exclusive interrupt controller handle.
    pub fn discard(self) {}
}
