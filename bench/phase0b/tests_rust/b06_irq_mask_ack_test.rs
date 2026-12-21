use core::mem::size_of;
use core::ptr::{addr_of, addr_of_mut, read_volatile, write_volatile};
use solution::*;

#[test]
fn test_irq_unmask_mask_and_bounds() {
    assert_eq!(size_of::<IrqRegs>(), 12);

    let mut regs = IrqRegs {
        pending: 0,
        enable: 0,
        ack: 0,
    };
    let regs_ptr: *mut IrqRegs = &mut regs;
    let base = regs_ptr as usize;

    let mut ctrl = IrqCtrl::map_at(base);
    ctrl.unmask(3);
    ctrl.unmask(31);
    ctrl.unmask(32);
    assert_eq!(
        unsafe { read_volatile(addr_of!((*regs_ptr).enable)) },
        0x8000_0008
    );

    ctrl.mask(3);
    ctrl.mask(40);
    assert_eq!(
        unsafe { read_volatile(addr_of!((*regs_ptr).enable)) },
        0x8000_0000
    );

    ctrl.discard();
}

#[test]
fn test_irq_ack_highest_pending_selects_lowest_enabled_bit() {
    let mut regs = IrqRegs {
        pending: 0x0000_0016,
        enable: 0x0000_0014,
        ack: 0,
    };
    let regs_ptr: *mut IrqRegs = &mut regs;
    let base = regs_ptr as usize;

    let mut ctrl = IrqCtrl::map_at(base);
    assert_eq!(ctrl.ack_highest_pending(), Some(2));
    assert_eq!(unsafe { read_volatile(addr_of!((*regs_ptr).ack)) }, 0x04);

    unsafe {
        write_volatile(addr_of_mut!((*regs_ptr).pending), 0x0000_0001);
    }
    assert_eq!(ctrl.ack_highest_pending(), None);

    ctrl.discard();
}
