use core::mem::size_of;
use core::ptr::{addr_of, read_volatile};
use solution::*;

#[test]
fn test_watchdog_zero_timeout_fails_without_mmio_writes() {
    assert_eq!(size_of::<WdtRegs>(), 16);

    let mut regs = WdtRegs {
        lock: 0,
        load: 777,
        ctrl: 0,
        feed: 0,
    };
    let regs_ptr: *mut WdtRegs = &mut regs;
    let base = regs_ptr as usize;

    assert!(matches!(
        Watchdog::enable(base, 0),
        Err(WdtErr::ZeroTimeout)
    ));
    assert_eq!(unsafe { read_volatile(addr_of!((*regs_ptr).load)) }, 777);
}

#[test]
fn test_watchdog_enable_kick_and_disable_relocks() {
    let mut regs = WdtRegs {
        lock: 0,
        load: 0,
        ctrl: 0,
        feed: 0,
    };
    let regs_ptr: *mut WdtRegs = &mut regs;
    let base = regs_ptr as usize;

    let mut wdt = Watchdog::enable(base, 5000).expect("non-zero timeout should succeed");
    assert_eq!(unsafe { read_volatile(addr_of!((*regs_ptr).load)) }, 5000);
    assert_eq!(unsafe { read_volatile(addr_of!((*regs_ptr).ctrl)) }, 1);
    assert_eq!(unsafe { read_volatile(addr_of!((*regs_ptr).lock)) }, 0);

    wdt.kick();
    assert_eq!(
        unsafe { read_volatile(addr_of!((*regs_ptr).feed)) },
        0xCAFE_BABE
    );
    assert_eq!(unsafe { read_volatile(addr_of!((*regs_ptr).lock)) }, 0);

    wdt.disable();
    assert_eq!(unsafe { read_volatile(addr_of!((*regs_ptr).ctrl)) }, 0);
    assert_eq!(unsafe { read_volatile(addr_of!((*regs_ptr).lock)) }, 0);
}
