use solution::*;

struct FakeCache {
    entries: Vec<Profile>,
    puts: u32,
}

impl Cache for FakeCache {
    fn get_profile(&self, id: u64) -> Option<Profile> {
        self.entries.iter().copied().find(|p| p.id == id)
    }

    fn put_profile(&mut self, p: Profile) {
        self.puts += 1;
        self.entries.push(p);
    }
}

struct FakeRepo {
    entries: Vec<Profile>,
    fail_err: Option<StoreErr>,
}

impl ProfileRepo for FakeRepo {
    fn fetch_profile(&self, id: u64) -> Result<Profile, StoreErr> {
        if let Some(e) = self.fail_err {
            return Err(e);
        }
        self.entries
            .iter()
            .copied()
            .find(|p| p.id == id)
            .ok_or(StoreErr::NotFound)
    }
}

#[test]
fn test_load_profile_cache_hit_skips_repo_and_miss_backfills() {
    let mut cache = FakeCache {
        entries: vec![Profile { id: 1, tier: 9 }],
        puts: 0,
    };
    let repo_entries = vec![Profile { id: 2, tier: 3 }];
    let down_repo = FakeRepo {
        entries: repo_entries.clone(),
        fail_err: Some(StoreErr::BackendDown),
    };

    assert_eq!(
        load_profile(&mut cache, &down_repo, 1),
        Ok(Profile { id: 1, tier: 9 })
    );
    assert_eq!(cache.puts, 0);

    let ok_repo = FakeRepo {
        entries: repo_entries,
        fail_err: None,
    };
    assert_eq!(
        load_profile(&mut cache, &ok_repo, 2),
        Ok(Profile { id: 2, tier: 3 })
    );
    assert_eq!(cache.puts, 1);

    assert_eq!(
        load_profile(&mut cache, &down_repo, 2),
        Ok(Profile { id: 2, tier: 3 })
    );
    assert_eq!(cache.puts, 1);
}

#[test]
fn test_load_profile_propagates_repo_error_without_caching() {
    let mut cache = FakeCache {
        entries: Vec::new(),
        puts: 0,
    };
    let repo = FakeRepo {
        entries: Vec::new(),
        fail_err: None,
    };

    assert_eq!(load_profile(&mut cache, &repo, 99), Err(StoreErr::NotFound));
    assert_eq!(cache.puts, 0);
    assert!(cache.entries.is_empty());

    let down_repo = FakeRepo {
        entries: vec![Profile { id: 99, tier: 1 }],
        fail_err: Some(StoreErr::BackendDown),
    };
    assert_eq!(
        load_profile(&mut cache, &down_repo, 99),
        Err(StoreErr::BackendDown)
    );
    assert_eq!(cache.puts, 0);
    assert!(cache.entries.is_empty());
}
