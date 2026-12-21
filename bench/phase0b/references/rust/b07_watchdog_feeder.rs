use core::mem::size_of;
use core::ptr::{addr_of_mut, write_volatile};

const WDT_UNLOCK_KEY: u32 = 0x1ACC_E551;
const WDT_FEED_KEY: u32 = 0xCAFE_BABE;

/// Memory-mapped lock-protected watchdog timer register block.
#[repr(C)]
pub struct WdtRegs {
    pub lock: u32,
    pub load: u32,
    pub ctrl: u32,
    pub feed: u32,
}

const _: () = assert!(size_of::<WdtRegs>() == 16);

/// Errors returned when configuring the watchdog timer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WdtErr {
    ZeroTimeout,
}

/// Exclusive owner of a mapped watchdog timer register block.
pub struct Watchdog {
    regs: *mut WdtRegs,
}

impl Watchdog {
    /// Validates `timeout_ticks != 0`, unlocks, configures and enables the watchdog, then relocks.
    pub fn enable(base_addr: usize, timeout_ticks: u32) -> Result<Self, WdtErr> {
        if timeout_ticks == 0 {
            return Err(WdtErr::ZeroTimeout);
        }
        let regs = base_addr as *mut WdtRegs;
        // SAFETY: `regs` points to a valid `WdtRegs` block mapped for MMIO/RAM access.
        unsafe {
            write_volatile(addr_of_mut!((*regs).lock), WDT_UNLOCK_KEY);
            write_volatile(addr_of_mut!((*regs).load), timeout_ticks);
            write_volatile(addr_of_mut!((*regs).ctrl), 1);
            write_volatile(addr_of_mut!((*regs).lock), 0);
        }
        Ok(Self { regs })
    }

    /// Unlocks the watchdog, writes the feed magic key, and relocks.
    pub fn kick(&mut self) {
        // SAFETY: `self.regs` points to a valid `WdtRegs` block mapped for MMIO/RAM access.
        unsafe {
            write_volatile(addr_of_mut!((*self.regs).lock), WDT_UNLOCK_KEY);
            write_volatile(addr_of_mut!((*self.regs).feed), WDT_FEED_KEY);
            write_volatile(addr_of_mut!((*self.regs).lock), 0);
        }
    }

    /// Unlocks the watchdog, disables it, relocks, and consumes the handle.
    pub fn disable(self) {
        // SAFETY: `self.regs` points to a valid `WdtRegs` block mapped for MMIO/RAM access.
        unsafe {
            write_volatile(addr_of_mut!((*self.regs).lock), WDT_UNLOCK_KEY);
            write_volatile(addr_of_mut!((*self.regs).ctrl), 0);
            write_volatile(addr_of_mut!((*self.regs).lock), 0);
        }
        self.discard();
    }

    /// Consumes and releases the exclusive watchdog handle.
    pub fn discard(self) {}
}
