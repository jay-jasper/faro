use core::mem::size_of;
use core::ptr::{addr_of, addr_of_mut, read_volatile, write_volatile};

/// Memory-mapped NS16550-compatible UART register block.
#[repr(C)]
pub struct UartRegs {
    pub thr: u8,
    _reserved: [u8; 4],
    pub lsr: u8,
}

const _: () = assert!(size_of::<UartRegs>() == 6);

/// Abstract byte-oriented UART transmit interface.
pub trait Uart {
    fn write_byte(&mut self, b: u8);
}

/// Exclusive owner of a mapped UART register block.
pub struct UartTx {
    regs: *mut UartRegs,
}

impl UartTx {
    /// Maps a `UartRegs` register block at `base_addr`.
    pub fn map_at(base_addr: usize) -> Self {
        Self {
            regs: base_addr as *mut UartRegs,
        }
    }

    /// Consumes and releases the exclusive driver handle.
    pub fn discard(self) {}
}

impl Uart for UartTx {
    fn write_byte(&mut self, b: u8) {
        // SAFETY: `self.regs` points to a valid `UartRegs` block mapped for MMIO/RAM access.
        unsafe {
            while (read_volatile(addr_of!((*self.regs).lsr)) & 0x20) == 0 {}
            write_volatile(addr_of_mut!((*self.regs).thr), b);
        }
    }
}

fn send_via_uart(uart: &mut dyn Uart, msg: &str) {
    for b in msg.bytes() {
        uart.write_byte(b);
    }
}

/// Maps a UART at `base_addr`, transmits all bytes of `msg`, and discards the handle.
pub fn uart_send_str(base_addr: usize, msg: &str) {
    let mut dev = UartTx::map_at(base_addr);
    send_via_uart(&mut dev, msg);
    dev.discard();
}
