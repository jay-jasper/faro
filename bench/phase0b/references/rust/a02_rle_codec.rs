#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RleRun {
    pub byte: u8,
    pub count: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RleErr {
    ZeroCount,
}

pub fn rle_encode(data: &[u8]) -> Vec<RleRun> {
    let mut out = Vec::new();
    let Some((&first, rest)) = data.split_first() else {
        return out;
    };

    let mut cur = first;
    let mut count: u32 = 1;
    for &b in rest {
        if b == cur {
            count += 1;
        } else {
            out.push(RleRun { byte: cur, count });
            cur = b;
            count = 1;
        }
    }
    out.push(RleRun { byte: cur, count });
    out
}

pub fn rle_decode(runs: &[RleRun]) -> Result<Vec<u8>, RleErr> {
    let mut out = Vec::new();
    for &run in runs {
        if run.count == 0 {
            return Err(RleErr::ZeroCount);
        }
        for _ in 0..run.count {
            out.push(run.byte);
        }
    }
    Ok(out)
}
