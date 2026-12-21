#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DbErr {
    NotFound,
    Timeout,
    Conflict,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderErr {
    UserNotFound,
    InvalidAmount,
    InactiveUser,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaceOrderErr {
    Order(OrderErr),
    Db(DbErr),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct User {
    pub id: u64,
    pub active: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OrderReq {
    pub user_id: u64,
    pub amount_cents: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OrderId {
    pub raw: u64,
}

pub trait Db {
    fn find_user(&self, id: u64) -> Result<User, DbErr>;
    fn insert_order(&self, user_id: u64, amount_cents: u64) -> Result<OrderId, DbErr>;
}

pub fn place_order<D: Db + ?Sized>(db: &D, req: OrderReq) -> Result<OrderId, PlaceOrderErr> {
    if req.amount_cents == 0 {
        return Err(PlaceOrderErr::Order(OrderErr::InvalidAmount));
    }

    let user = match db.find_user(req.user_id) {
        Ok(u) => u,
        Err(DbErr::NotFound) => return Err(PlaceOrderErr::Order(OrderErr::UserNotFound)),
        Err(e) => return Err(PlaceOrderErr::Db(e)),
    };

    if !user.active {
        return Err(PlaceOrderErr::Order(OrderErr::InactiveUser));
    }

    db.insert_order(user.id, req.amount_cents)
        .map_err(PlaceOrderErr::Db)
}
