use core::mem::size_of;
use core::ptr::{addr_of, addr_of_mut, read_volatile, write_volatile};

/// Memory-mapped GPIO port register block.
#[repr(C)]
pub struct GpioRegs {
    pub dir: u32,
    pub out: u32,
    pub input: u32,
}

const _: () = assert!(size_of::<GpioRegs>() == 12);

/// Exclusive owner of a mapped GPIO register block.
pub struct GpioPort {
    regs: *mut GpioRegs,
}

impl GpioPort {
    /// Maps a `GpioRegs` register block at `base_addr`.
    pub fn map_at(base_addr: usize) -> Self {
        Self {
            regs: base_addr as *mut GpioRegs,
        }
    }

    /// Sets output direction bits for all pins in `mask`.
    pub fn set_output_mask(&mut self, mask: u32) {
        // SAFETY: `self.regs` points to a valid `GpioRegs` block mapped for MMIO/RAM access.
        unsafe {
            let cur = read_volatile(addr_of!((*self.regs).dir));
            write_volatile(addr_of_mut!((*self.regs).dir), cur | mask);
        }
    }

    /// Sets (`high == true`) or clears (`high == false`) the output latch bits in `mask`.
    pub fn write_pins(&mut self, mask: u32, high: bool) {
        // SAFETY: `self.regs` points to a valid `GpioRegs` block mapped for MMIO/RAM access.
        unsafe {
            let cur = read_volatile(addr_of!((*self.regs).out));
            let next = if high { cur | mask } else { cur & !mask };
            write_volatile(addr_of_mut!((*self.regs).out), next);
        }
    }

    /// Reads the current input pin bitmask.
    pub fn read_pins(&self) -> u32 {
        // SAFETY: `self.regs` points to a valid `GpioRegs` block mapped for MMIO/RAM access.
        unsafe { read_volatile(addr_of!((*self.regs).input)) }
    }

    /// Consumes and releases the exclusive port handle.
    pub fn discard(self) {}
}
