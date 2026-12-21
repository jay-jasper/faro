use core::mem::size_of;
use core::ptr::{addr_of, addr_of_mut, read_volatile, write_volatile};
use solution::*;

#[test]
fn test_dma_init_validation_and_register_setup() {
    assert_eq!(size_of::<DmaRingRegs>(), 16);

    let mut regs = DmaRingRegs {
        ring_base: 99,
        ring_len: 0,
        tail: 0,
        head: 0,
    };
    let regs_ptr: *mut DmaRingRegs = &mut regs;
    let base = regs_ptr as usize;

    assert!(matches!(
        DmaTxRing::init(base, 0x8000_0000, 0),
        Err(DmaErr::InvalidCap)
    ));
    assert!(matches!(
        DmaTxRing::init(base, 0x8000_0000, 1),
        Err(DmaErr::InvalidCap)
    ));
    assert_eq!(
        unsafe { read_volatile(addr_of!((*regs_ptr).ring_base)) },
        99
    );

    let ring = DmaTxRing::init(base, 0x8000_0000, 4).expect("limit >= 2 should succeed");
    assert_eq!(
        unsafe { read_volatile(addr_of!((*regs_ptr).ring_base)) },
        0x8000_0000
    );
    assert_eq!(unsafe { read_volatile(addr_of!((*regs_ptr).ring_len)) }, 4);
    assert_eq!(unsafe { read_volatile(addr_of!((*regs_ptr).tail)) }, 0);

    ring.discard();
}

#[test]
fn test_dma_submit_wrap_and_ring_full() {
    let mut regs = DmaRingRegs {
        ring_base: 0,
        ring_len: 0,
        tail: 0,
        head: 0,
    };
    let regs_ptr: *mut DmaRingRegs = &mut regs;
    let base = regs_ptr as usize;

    let mut ring = DmaTxRing::init(base, 0x9000_0000, 3).expect("valid ring init");

    assert_eq!(ring.submit_one(), Ok(1));
    assert_eq!(unsafe { read_volatile(addr_of!((*regs_ptr).tail)) }, 1);

    assert_eq!(ring.submit_one(), Ok(2));
    assert_eq!(unsafe { read_volatile(addr_of!((*regs_ptr).tail)) }, 2);

    assert_eq!(ring.submit_one(), Err(DmaErr::RingFull));
    assert_eq!(unsafe { read_volatile(addr_of!((*regs_ptr).tail)) }, 2);

    unsafe {
        write_volatile(addr_of_mut!((*regs_ptr).head), 2);
    }
    assert_eq!(ring.submit_one(), Ok(0));
    assert_eq!(unsafe { read_volatile(addr_of!((*regs_ptr).tail)) }, 0);

    ring.discard();
}
