use std::cell::Cell;

use solution::*;

struct FakeDb {
    has_user: bool,
    user_id: u64,
    user_active: bool,
    fail_find: Option<DbErr>,
    fail_insert: Option<DbErr>,
    next_order_id: u64,
    find_calls: Cell<u32>,
    insert_calls: Cell<u32>,
}

impl FakeDb {
    fn new(
        has_user: bool,
        user_id: u64,
        user_active: bool,
        fail_find: Option<DbErr>,
        fail_insert: Option<DbErr>,
        next_order_id: u64,
    ) -> Self {
        Self {
            has_user,
            user_id,
            user_active,
            fail_find,
            fail_insert,
            next_order_id,
            find_calls: Cell::new(0),
            insert_calls: Cell::new(0),
        }
    }
}

impl Db for FakeDb {
    fn find_user(&self, id: u64) -> Result<User, DbErr> {
        self.find_calls.set(self.find_calls.get() + 1);
        if let Some(e) = self.fail_find {
            return Err(e);
        }
        if self.has_user && self.user_id == id {
            return Ok(User {
                id: self.user_id,
                active: self.user_active,
            });
        }
        Err(DbErr::NotFound)
    }

    fn insert_order(&self, _user_id: u64, _amount_cents: u64) -> Result<OrderId, DbErr> {
        self.insert_calls.set(self.insert_calls.get() + 1);
        if let Some(e) = self.fail_insert {
            return Err(e);
        }
        Ok(OrderId {
            raw: self.next_order_id,
        })
    }
}

#[test]
fn test_place_order_succeeds_for_active_user_and_rejects_zero_amount() {
    let db = FakeDb::new(true, 7, true, None, None, 501);
    let ok_res = place_order(
        &db,
        OrderReq {
            user_id: 7,
            amount_cents: 1500,
        },
    );
    assert_eq!(ok_res, Ok(OrderId { raw: 501 }));
    assert_eq!(db.find_calls.get(), 1);
    assert_eq!(db.insert_calls.get(), 1);

    let db_err = FakeDb::new(false, 0, false, Some(DbErr::Timeout), None, 0);
    let bad_amt = place_order(
        &db_err,
        OrderReq {
            user_id: 7,
            amount_cents: 0,
        },
    );
    assert_eq!(bad_amt, Err(PlaceOrderErr::Order(OrderErr::InvalidAmount)));
    assert_eq!(db_err.find_calls.get(), 0);
    assert_eq!(db_err.insert_calls.get(), 0);
}

#[test]
fn test_place_order_maps_not_found_checks_active_and_propagates_db_errors() {
    let missing = FakeDb::new(false, 0, false, None, None, 1);
    assert_eq!(
        place_order(
            &missing,
            OrderReq {
                user_id: 7,
                amount_cents: 100
            }
        ),
        Err(PlaceOrderErr::Order(OrderErr::UserNotFound))
    );
    assert_eq!(missing.insert_calls.get(), 0);

    let inactive = FakeDb::new(true, 7, false, None, None, 1);
    assert_eq!(
        place_order(
            &inactive,
            OrderReq {
                user_id: 7,
                amount_cents: 100
            }
        ),
        Err(PlaceOrderErr::Order(OrderErr::InactiveUser))
    );
    assert_eq!(inactive.insert_calls.get(), 0);

    let timeout_db = FakeDb::new(false, 0, false, Some(DbErr::Timeout), None, 1);
    assert_eq!(
        place_order(
            &timeout_db,
            OrderReq {
                user_id: 7,
                amount_cents: 100
            }
        ),
        Err(PlaceOrderErr::Db(DbErr::Timeout))
    );

    let conflict_db = FakeDb::new(true, 7, true, None, Some(DbErr::Conflict), 1);
    assert_eq!(
        place_order(
            &conflict_db,
            OrderReq {
                user_id: 7,
                amount_cents: 100
            }
        ),
        Err(PlaceOrderErr::Db(DbErr::Conflict))
    );
}
