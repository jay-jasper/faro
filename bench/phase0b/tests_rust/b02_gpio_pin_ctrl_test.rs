use core::mem::size_of;
use core::ptr::{addr_of, addr_of_mut, read_volatile, write_volatile};
use solution::*;

#[test]
fn test_gpio_set_output_mask_and_write_pins() {
    assert_eq!(size_of::<GpioRegs>(), 12);

    let mut regs = GpioRegs {
        dir: 0x0001,
        out: 0x000f,
        input: 0,
    };
    let regs_ptr: *mut GpioRegs = &mut regs;
    let base = regs_ptr as usize;

    let mut gpio = GpioPort::map_at(base);
    gpio.set_output_mask(0x000c);
    let dir = unsafe { read_volatile(addr_of!((*regs_ptr).dir)) };
    assert_eq!(dir, 0x000d);

    gpio.write_pins(0x0005, false);
    let out_cleared = unsafe { read_volatile(addr_of!((*regs_ptr).out)) };
    assert_eq!(out_cleared, 0x000a);

    gpio.write_pins(0x0010, true);
    let out_set = unsafe { read_volatile(addr_of!((*regs_ptr).out)) };
    assert_eq!(out_set, 0x001a);

    gpio.discard();
}

#[test]
fn test_gpio_read_pins_reflects_input_register() {
    let mut regs = GpioRegs {
        dir: 0,
        out: 0,
        input: 0xdead_beef,
    };
    let regs_ptr: *mut GpioRegs = &mut regs;
    let base = regs_ptr as usize;

    let gpio = GpioPort::map_at(base);
    assert_eq!(gpio.read_pins(), 0xdead_beef);

    unsafe {
        write_volatile(addr_of_mut!((*regs_ptr).input), 0x0000_0042);
    }
    assert_eq!(gpio.read_pins(), 0x0000_0042);

    gpio.discard();
}
