#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreErr {
    NotFound,
    BackendDown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Profile {
    pub id: u64,
    pub tier: u32,
}

pub trait Cache {
    fn get_profile(&self, id: u64) -> Option<Profile>;
    fn put_profile(&mut self, p: Profile);
}

pub trait ProfileRepo {
    fn fetch_profile(&self, id: u64) -> Result<Profile, StoreErr>;
}

pub fn load_profile<C: Cache + ?Sized, R: ProfileRepo + ?Sized>(
    cache: &mut C,
    repo: &R,
    id: u64,
) -> Result<Profile, StoreErr> {
    if let Some(p) = cache.get_profile(id) {
        return Ok(p);
    }
    let p = repo.fetch_profile(id)?;
    cache.put_profile(p);
    Ok(p)
}
