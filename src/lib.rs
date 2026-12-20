//! The host and the guest build from the same closed set of test scenarios.
use anyhow::{Result, ensure};
use serde::Deserialize;

pub const SECTORS: u64 = 131072;
pub const DISK_BYTES: u64 = SECTORS * 512;
pub const DELAY_MS: u64 = 1200;
pub const BLOCK: usize = 4096;
pub const POWER_SLOT: usize = 256;
pub const POWER_BLOCKS: usize = 3;
pub const POWER_SEED: u32 = 1427;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fault {
    Read,
    Write,
    Flush,
    SqliteWal,
    WrongDisk,
    Flap,
}

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Scenario {
    version: u32,
    pub seed: u32,
    pub outage_ms: u64,
    pub faults: Vec<Fault>,
    #[serde(default)]
    pub crash_after_sync: bool,
}

impl Scenario {
    pub fn load(name: &str) -> Result<Self> {
        Self::parse(match name {
            "writable" => include_str!("../scenarios/writable.json"),
            "stress" => include_str!("../scenarios/stress.json"),
            "crash" => include_str!("../scenarios/crash.json"),
            _ => anyhow::bail!("unknown scenario"),
        })
    }

    fn parse(data: &str) -> Result<Self> {
        let conf: Self = serde_json::from_str(data)?;
        ensure!(conf.version == 1, "unknown config version");
        ensure!(
            (DELAY_MS + 500..=10000).contains(&conf.outage_ms),
            "outage must outlast the delay"
        );
        ensure!((1..=64).contains(&conf.faults.len()), "invalid fault count");
        Ok(conf)
    }
}

/// Precomputed bytes distinguish a stale record from the current generation.
pub fn record(seed: u32, sequence: usize) -> [u8; BLOCK] {
    let mut data = [0; BLOCK];
    data[..8].copy_from_slice(&(sequence as u64).to_le_bytes());
    let mut state = seed ^ (sequence as u32);
    for part in data[8..BLOCK - 4].as_chunks_mut::<4>().0 {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        part.copy_from_slice(&state.to_le_bytes());
    }
    let crc = crc32fast::hash(&data[..BLOCK - 4]);
    data[BLOCK - 4..].copy_from_slice(&crc.to_le_bytes());
    data
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn strict_scenarios() {
        for name in ["stress", "writable", "crash"] {
            Scenario::load(name).unwrap();
        }
        let input = include_str!("../scenarios/writable.json");
        for broken in [
            input.replace("5000", "10"),
            input.replace("5000", "15000"),
            input.replace("read", "whatever"),
            input.replace("1427", "1,\"path\":\"/dev/sda\""),
            input.replace("version\": 1", "version\": 99"),
        ] {
            assert!(Scenario::parse(&broken).is_err());
        }
    }
    #[test]
    fn record_crc_covers_sequence_and_payload() {
        let mut data = record(3, 1);
        assert_ne!(data, record(3, 2));
        let crc = data[BLOCK - 4..].to_vec();
        assert_eq!(crc, crc32fast::hash(&data[..BLOCK - 4]).to_le_bytes());
        for i in [0, 8, BLOCK - 5] {
            data[i] ^= 1;
            assert_ne!(crc, crc32fast::hash(&data[..BLOCK - 4]).to_le_bytes());
            data[i] ^= 1;
        }
    }
}
