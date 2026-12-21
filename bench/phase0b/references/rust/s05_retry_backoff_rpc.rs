#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RpcErr {
    Transient,
    Fatal,
    InvalidConfig,
}

pub trait RpcClient {
    fn send(&mut self, payload: u64) -> Result<u64, RpcErr>;
}

pub trait Sleeper {
    fn sleep_ms(&mut self, ms: u64);
}

pub fn call_with_retry<C: RpcClient + ?Sized, S: Sleeper + ?Sized>(
    client: &mut C,
    sleeper: &mut S,
    payload: u64,
    max_attempts: u32,
    base_backoff_ms: u64,
) -> Result<u64, RpcErr> {
    if max_attempts == 0 {
        return Err(RpcErr::InvalidConfig);
    }

    let mut delay = base_backoff_ms;
    for attempt in 0..max_attempts {
        match client.send(payload) {
            Ok(v) => return Ok(v),
            Err(RpcErr::Fatal) => return Err(RpcErr::Fatal),
            Err(RpcErr::InvalidConfig) => return Err(RpcErr::InvalidConfig),
            Err(RpcErr::Transient) => {
                if attempt + 1 == max_attempts {
                    return Err(RpcErr::Transient);
                }
                sleeper.sleep_ms(delay);
                delay = delay.saturating_mul(2);
            }
        }
    }

    Err(RpcErr::Transient)
}
