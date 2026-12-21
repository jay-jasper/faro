use solution::*;

struct FakeClock {
    t: u64,
}

impl Clock for FakeClock {
    fn now(&self) -> u64 {
        self.t
    }
}

#[test]
fn test_transfer_conserves_balance_updates_timestamps_and_allows_exact_drain() {
    let clk = FakeClock { t: 5555 };
    let mut a = Account {
        id: 1,
        balance: 100,
        frozen: false,
        updated_at: 10,
    };
    let mut b = Account {
        id: 2,
        balance: 25,
        frozen: false,
        updated_at: 20,
    };
    let old_total = a.balance + b.balance;

    let res = transfer(&clk, &mut a, &mut b, 100);
    assert_eq!(res, Ok((0, 125)));
    assert_eq!(a.balance, 0);
    assert_eq!(b.balance, 125);
    assert_eq!(a.balance + b.balance, old_total);
    assert_eq!(a.updated_at, 5555);
    assert_eq!(b.updated_at, 5555);

    // Also works with a closure Clock
    let mut c = Account {
        id: 3,
        balance: 40,
        frozen: false,
        updated_at: 0,
    };
    let clk_fn = || 7777;
    assert_eq!(transfer(&clk_fn, &mut b, &mut c, 25), Ok((100, 65)));
    assert_eq!(b.updated_at, 7777);
    assert_eq!(c.updated_at, 7777);
}

#[test]
fn test_transfer_validation_errors_preserve_balances_and_timestamps() {
    let clk = FakeClock { t: 9999 };

    let mut a1 = Account {
        id: 1,
        balance: 100,
        frozen: false,
        updated_at: 11,
    };
    let mut a1_dup = Account {
        id: 1,
        balance: 100,
        frozen: false,
        updated_at: 12,
    };
    assert_eq!(
        transfer(&clk, &mut a1, &mut a1_dup, 10),
        Err(TransferErr::SameAccount)
    );
    assert_eq!(a1.balance, 100);
    assert_eq!(a1.updated_at, 11);
    assert_eq!(a1_dup.balance, 100);
    assert_eq!(a1_dup.updated_at, 12);

    let mut b = Account {
        id: 2,
        balance: 50,
        frozen: false,
        updated_at: 22,
    };
    assert_eq!(
        transfer(&clk, &mut a1, &mut b, 0),
        Err(TransferErr::ZeroAmount)
    );
    assert_eq!((a1.balance, a1.updated_at), (100, 11));
    assert_eq!((b.balance, b.updated_at), (50, 22));

    let mut frozen_from = Account {
        id: 3,
        balance: 100,
        frozen: true,
        updated_at: 33,
    };
    assert_eq!(
        transfer(&clk, &mut frozen_from, &mut b, 10),
        Err(TransferErr::Frozen)
    );
    assert_eq!((frozen_from.balance, frozen_from.updated_at), (100, 33));
    assert_eq!((b.balance, b.updated_at), (50, 22));

    let mut frozen_to = Account {
        id: 4,
        balance: 50,
        frozen: true,
        updated_at: 44,
    };
    assert_eq!(
        transfer(&clk, &mut a1, &mut frozen_to, 10),
        Err(TransferErr::Frozen)
    );
    assert_eq!((a1.balance, a1.updated_at), (100, 11));
    assert_eq!((frozen_to.balance, frozen_to.updated_at), (50, 44));

    assert_eq!(
        transfer(&clk, &mut a1, &mut b, 101),
        Err(TransferErr::Insufficient)
    );
    assert_eq!((a1.balance, a1.updated_at), (100, 11));
    assert_eq!((b.balance, b.updated_at), (50, 22));
}
