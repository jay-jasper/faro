#[repr(C)]
pub struct UartRegs {
    pub thr: u8,
    pub lcr: u8,
    pub dll: u8,
    pub dlh: u8,
    pub lsr: u8,
}

pub trait Uart {
    fn write_byte(&mut self, b: u8);
}

pub struct UartTx {
    base_addr: usize,
}

impl UartTx {
    pub fn map_at(base_addr: usize) -> Self {
        assert!(base_addr != 0, "base_addr must be non-zero");
        Self { base_addr }
    }

    pub fn discard(self) {}

    fn reg_ptr(&self, offset: usize) -> *mut u8 {
        (self.base_addr + offset) as *mut u8
    }
}

impl Uart for UartTx {
    fn write_byte(&mut self, b: u8) {
        unsafe {
            while (self.reg_ptr(4).read_volatile() & 0x20) == 0 {}
            self.reg_ptr(0).write_volatile(b);
        }
    }
}

pub fn configure_baud(dev: &mut UartTx, clock_hz: u32, divisor: u32) -> u32 {
    assert!(clock_hz > 0, "clock_hz must be > 0");
    let lo = (divisor & 0xff) as u8;
    let hi = ((divisor >> 8) & 0xff) as u8;
    unsafe {
        dev.reg_ptr(1).write_volatile(0x80);
        dev.reg_ptr(2).write_volatile(lo);
        dev.reg_ptr(3).write_volatile(hi);
        dev.reg_ptr(1).write_volatile(0x03);
    }
    clock_hz / (16 * divisor)
}

pub fn uart_send_str(base_addr: usize, msg: &str) {
    let staged: Vec<u8> = msg.as_bytes().to_vec();
    let mut dev = UartTx::map_at(base_addr);
    for b in staged {
        dev.write_byte(b);
    }
    dev.discard();
}

pub fn debug_poke_thr(raw_addr: usize, byte: u8) {
    unsafe {
        (raw_addr as *mut u8).write_volatile(byte);
    }
}
