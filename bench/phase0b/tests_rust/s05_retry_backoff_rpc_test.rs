use solution::*;

struct FakeRpc {
    script: Vec<Option<RpcErr>>,
    idx: usize,
}

impl RpcClient for FakeRpc {
    fn send(&mut self, payload: u64) -> Result<u64, RpcErr> {
        let cur = self.idx;
        self.idx += 1;
        match self.script[cur] {
            Some(e) => Err(e),
            None => Ok(payload + 100),
        }
    }
}

struct FakeSleeper {
    delays: Vec<u64>,
}

impl Sleeper for FakeSleeper {
    fn sleep_ms(&mut self, ms: u64) {
        self.delays.push(ms);
    }
}

#[test]
fn test_retry_exponential_backoff_and_zero_max_attempts() {
    let mut rpc0 = FakeRpc {
        script: Vec::new(),
        idx: 0,
    };
    let mut slp0 = FakeSleeper { delays: Vec::new() };
    assert_eq!(
        call_with_retry(&mut rpc0, &mut slp0, 42, 0, 10),
        Err(RpcErr::InvalidConfig)
    );
    assert_eq!(rpc0.idx, 0);
    assert!(slp0.delays.is_empty());

    let mut rpc = FakeRpc {
        script: vec![
            Some(RpcErr::Transient),
            Some(RpcErr::Transient),
            None,
        ],
        idx: 0,
    };
    let mut slp = FakeSleeper { delays: Vec::new() };
    assert_eq!(call_with_retry(&mut rpc, &mut slp, 42, 4, 25), Ok(142));
    assert_eq!(rpc.idx, 3);
    assert_eq!(slp.delays, vec![25, 50]);
}

#[test]
fn test_retry_aborts_fatal_and_does_not_sleep_after_final_transient() {
    let mut rpc_f = FakeRpc {
        script: vec![Some(RpcErr::Transient), Some(RpcErr::Fatal), None],
        idx: 0,
    };
    let mut slp_f = FakeSleeper { delays: Vec::new() };
    assert_eq!(
        call_with_retry(&mut rpc_f, &mut slp_f, 7, 3, 15),
        Err(RpcErr::Fatal)
    );
    assert_eq!(rpc_f.idx, 2);
    assert_eq!(slp_f.delays, vec![15]);

    let mut rpc_cfg = FakeRpc {
        script: vec![Some(RpcErr::InvalidConfig), None],
        idx: 0,
    };
    let mut slp_cfg = FakeSleeper { delays: Vec::new() };
    assert_eq!(
        call_with_retry(&mut rpc_cfg, &mut slp_cfg, 7, 3, 15),
        Err(RpcErr::InvalidConfig)
    );
    assert_eq!(rpc_cfg.idx, 1);
    assert!(slp_cfg.delays.is_empty());

    let mut rpc_t = FakeRpc {
        script: vec![
            Some(RpcErr::Transient),
            Some(RpcErr::Transient),
            Some(RpcErr::Transient),
        ],
        idx: 0,
    };
    let mut slp_t = FakeSleeper { delays: Vec::new() };
    assert_eq!(
        call_with_retry(&mut rpc_t, &mut slp_t, 7, 3, 10),
        Err(RpcErr::Transient)
    );
    assert_eq!(rpc_t.idx, 3);
    assert_eq!(slp_t.delays, vec![10, 20]);
}
