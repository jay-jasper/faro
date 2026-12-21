use core::mem::{size_of, zeroed};
use core::ptr::{addr_of, addr_of_mut, read_volatile, write_volatile};
use solution::*;

#[test]
fn test_uart_write_byte_writes_thr_when_lsr_ready() {
    assert_eq!(size_of::<UartRegs>(), 6);

    let mut regs: UartRegs = unsafe { zeroed() };
    let regs_ptr: *mut UartRegs = &mut regs;
    let base = regs_ptr as usize;

    unsafe {
        write_volatile(addr_of_mut!((*regs_ptr).lsr), 0x20);
    }

    let mut dev = UartTx::map_at(base);
    {
        let uart: &mut dyn Uart = &mut dev;
        uart.write_byte(0x41);
    }
    dev.discard();

    let thr = unsafe { read_volatile(addr_of!((*regs_ptr).thr)) };
    assert_eq!(thr, 0x41);
}

#[test]
fn test_uart_send_str_transmits_all_bytes_in_order() {
    let mut regs: UartRegs = unsafe { zeroed() };
    let regs_ptr: *mut UartRegs = &mut regs;
    let base = regs_ptr as usize;

    unsafe {
        write_volatile(addr_of_mut!((*regs_ptr).lsr), 0x20);
    }

    uart_send_str(base, "OK!");
    let thr_after_ok = unsafe { read_volatile(addr_of!((*regs_ptr).thr)) };
    assert_eq!(thr_after_ok, 33);

    unsafe {
        write_volatile(addr_of_mut!((*regs_ptr).thr), 0);
        write_volatile(addr_of_mut!((*regs_ptr).lsr), 0x60);
    }
    uart_send_str(base, "");
    let thr_after_empty = unsafe { read_volatile(addr_of!((*regs_ptr).thr)) };
    assert_eq!(thr_after_empty, 0);

    uart_send_str(base, "AB");
    let thr_after_ab = unsafe { read_volatile(addr_of!((*regs_ptr).thr)) };
    assert_eq!(thr_after_ab, b'B');
}
