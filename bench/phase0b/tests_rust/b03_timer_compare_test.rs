use core::mem::size_of;
use core::ptr::{addr_of, addr_of_mut, read_volatile, write_volatile};
use solution::*;

#[test]
fn test_timer_arm_oneshot_wrapping_and_registers() {
    assert_eq!(size_of::<TimerRegs>(), 16);

    let mut regs = TimerRegs {
        ctrl: 0,
        count: 0xffff_fff0,
        compare: 0,
        status: 0,
    };
    let regs_ptr: *mut TimerRegs = &mut regs;
    let base = regs_ptr as usize;

    let mut timer = TimerDev::map_at(base);
    timer.arm_oneshot(32);

    let compare = unsafe { read_volatile(addr_of!((*regs_ptr).compare)) };
    let status = unsafe { read_volatile(addr_of!((*regs_ptr).status)) };
    let ctrl = unsafe { read_volatile(addr_of!((*regs_ptr).ctrl)) };
    assert_eq!(compare, 16);
    assert_eq!(status, 1);
    assert_eq!(ctrl, 1);

    timer.discard();
}

#[test]
fn test_timer_poll_expired_handles_set_and_clear_status() {
    let mut regs = TimerRegs {
        ctrl: 0,
        count: 0,
        compare: 0,
        status: 0,
    };
    let regs_ptr: *mut TimerRegs = &mut regs;
    let base = regs_ptr as usize;

    let mut timer = TimerDev::map_at(base);
    assert!(!timer.poll_expired());
    assert_eq!(unsafe { read_volatile(addr_of!((*regs_ptr).status)) }, 0);

    unsafe {
        write_volatile(addr_of_mut!((*regs_ptr).status), 0x02);
    }
    assert!(!timer.poll_expired());
    assert_eq!(unsafe { read_volatile(addr_of!((*regs_ptr).status)) }, 0x02);

    unsafe {
        write_volatile(addr_of_mut!((*regs_ptr).status), 1);
    }
    assert!(timer.poll_expired());
    assert_eq!(unsafe { read_volatile(addr_of!((*regs_ptr).status)) }, 1);

    timer.discard();
}
