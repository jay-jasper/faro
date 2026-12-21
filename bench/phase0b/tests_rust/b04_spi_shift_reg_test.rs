use core::mem::size_of;
use core::ptr::{addr_of, addr_of_mut, read_volatile, write_volatile};
use solution::*;

#[test]
fn test_spi_transfer_byte_writes_tx_and_masks_rx() {
    assert_eq!(size_of::<SpiRegs>(), 16);

    let mut regs = SpiRegs {
        ctrl: 0,
        status: 0x03,
        tx: 0,
        rx: 0xabcd_005a,
    };
    let regs_ptr: *mut SpiRegs = &mut regs;
    let base = regs_ptr as usize;

    let mut spi = SpiMaster::map_at(base);
    let got = spi.transfer_byte(0xa5);
    assert_eq!(unsafe { read_volatile(addr_of!((*regs_ptr).tx)) }, 0xa5);
    assert_eq!(got, 0x5a);

    spi.discard();
}

#[test]
fn test_spi_sequential_transfers_update_tx_and_read_rx() {
    let mut regs = SpiRegs {
        ctrl: 0,
        status: 0x03,
        tx: 0,
        rx: 0,
    };
    let regs_ptr: *mut SpiRegs = &mut regs;
    let base = regs_ptr as usize;

    let mut spi = SpiMaster::map_at(base);

    unsafe {
        write_volatile(addr_of_mut!((*regs_ptr).rx), 0x11);
    }
    assert_eq!(spi.transfer_byte(0x01), 0x11);
    assert_eq!(unsafe { read_volatile(addr_of!((*regs_ptr).tx)) }, 0x01);

    unsafe {
        write_volatile(addr_of_mut!((*regs_ptr).rx), 0xff);
    }
    assert_eq!(spi.transfer_byte(0xfe), 0xff);
    assert_eq!(unsafe { read_volatile(addr_of!((*regs_ptr).tx)) }, 0xfe);

    spi.discard();
}
