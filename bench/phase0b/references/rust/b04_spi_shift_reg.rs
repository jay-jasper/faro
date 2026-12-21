use core::mem::size_of;
use core::ptr::{addr_of, addr_of_mut, read_volatile, write_volatile};

/// Memory-mapped SPI master register block.
#[repr(C)]
pub struct SpiRegs {
    pub ctrl: u32,
    pub status: u32,
    pub tx: u32,
    pub rx: u32,
}

const _: () = assert!(size_of::<SpiRegs>() == 16);

/// Exclusive owner of a mapped SPI master register block.
pub struct SpiMaster {
    regs: *mut SpiRegs,
}

impl SpiMaster {
    /// Maps an `SpiRegs` register block at `base_addr`.
    pub fn map_at(base_addr: usize) -> Self {
        Self {
            regs: base_addr as *mut SpiRegs,
        }
    }

    /// Waits for TX-empty, writes `out_byte`, waits for RX-ready, and returns the received byte.
    pub fn transfer_byte(&mut self, out_byte: u8) -> u8 {
        // SAFETY: `self.regs` points to a valid `SpiRegs` block mapped for MMIO/RAM access.
        unsafe {
            while (read_volatile(addr_of!((*self.regs).status)) & 0x01) == 0 {}
            write_volatile(addr_of_mut!((*self.regs).tx), out_byte as u32);
            while (read_volatile(addr_of!((*self.regs).status)) & 0x02) == 0 {}
            let raw = read_volatile(addr_of!((*self.regs).rx));
            (raw & 0xff) as u8
        }
    }

    /// Consumes and releases the exclusive SPI master handle.
    pub fn discard(self) {}
}
