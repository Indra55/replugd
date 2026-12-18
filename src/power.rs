//! Replay the two serial overwrites in our QEMU blklogwrites v1 trace.
//! This accepts only the closed, single-block workload in guest/workload.rs.
//! Format reference: https://github.com/qemu/qemu/blob/master/block/blklogwrites.c
use anyhow::{Result, ensure};
use replugd::{BLOCK, DISK_BYTES, POWER_SEED, POWER_SLOT, record};
use std::{fs::File, io::Read, os::unix::fs::FileExt, path::Path};

const SECTOR: usize = 512;
const MAGIC: u64 = 0x6a736677736872;
const FLUSH: u64 = 1;
const FUA: u64 = 2;
const OFFSET: u64 = (POWER_SLOT * BLOCK) as u64;

fn field(header: &[u8; SECTOR], index: usize) -> u64 {
    let words = header.as_chunks::<8>().0;
    u64::from_le_bytes(words[index])
}

#[derive(Clone, Copy)]
enum Policy {
    HonorFlush,
    IgnoreFlush,
}

fn replay(mut trace: impl Read, policy: Policy) -> Result<[u8; BLOCK]> {
    let mut header = [0; SECTOR];
    trace.read_exact(&mut header)?;
    ensure!(
        field(&header, 0) == MAGIC && field(&header, 1) == 1 && field(&header, 3) == SECTOR as u64,
        "unexpected QEMU log format"
    );
    let entries = field(&header, 2);
    ensure!((2..=32).contains(&entries), "invalid entry count");
    let mut durable = [0; BLOCK];
    let mut volatile = [0; BLOCK];
    let mut writes = 0;
    for _ in 0..entries {
        trace.read_exact(&mut header)?;
        let flags = field(&header, 2);
        ensure!(
            field(&header, 3) == 0 && flags & !(FLUSH | FUA) == 0,
            "unsupported log entry"
        );
        if flags & FLUSH != 0 && matches!(policy, Policy::HonorFlush) {
            durable = volatile;
        }
        let sectors = field(&header, 1);
        if sectors == 0 {
            ensure!(flags == FLUSH, "invalid empty entry");
            continue;
        }
        ensure!(
            field(&header, 0) == OFFSET / SECTOR as u64 && sectors == (BLOCK / SECTOR) as u64,
            "unexpected write range"
        );
        trace.read_exact(&mut volatile)?;
        writes += 1;
        ensure!(
            volatile == record(POWER_SEED, writes),
            "unexpected write data"
        );
        if flags & FUA != 0 {
            durable = volatile;
        }
    }
    ensure!(
        writes == 2 && trace.read(&mut [0])? == 0,
        "incomplete experiment or trailing log bytes"
    );
    Ok(durable)
}

pub fn reconstruct(root: &Path) -> Result<()> {
    let trace = root.join("trace.raw");
    let synced = record(POWER_SEED, 1);
    let durable = replay(File::open(&trace)?, Policy::HonorFlush)?;
    ensure!(
        durable == synced,
        "last synced record missing or no volatile overwrite was dropped"
    );
    let dishonest = replay(File::open(trace)?, Policy::IgnoreFlush)?;
    ensure!(
        dishonest != synced,
        "negative control did not expose lost sync"
    );
    let recovered = File::create_new(root.join("cut.raw"))?;
    recovered.set_len(DISK_BYTES)?;
    recovered.write_all_at(&durable, OFFSET)?;
    recovered.sync_all()?;
    println!("LAB ignored-flush control detected data loss");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(fence: u64) -> Vec<u8> {
        let mut out = Vec::new();
        let header = |a: u64, b: u64, c: u64, d: u64| {
            let mut bytes = [0; SECTOR];
            for (chunk, x) in bytes.chunks_mut(8).zip([a, b, c, d]) {
                chunk.copy_from_slice(&x.to_le_bytes());
            }
            bytes
        };
        out.extend(header(MAGIC, 1, 2, SECTOR as u64));
        for seq in 1..=2 {
            out.extend(header(OFFSET / 512, 8, if seq == 1 { fence } else { 0 }, 0));
            out.extend(record(POWER_SEED, seq));
        }
        out
    }

    #[test]
    fn fua_keeps_first_generation_even_if_later_overwrite_is_lost() {
        let bytes = fixture(FUA);
        assert_eq!(
            replay(&bytes[..], Policy::HonorFlush).unwrap(),
            record(POWER_SEED, 1)
        );
        assert_eq!(
            replay(&fixture(0)[..], Policy::HonorFlush).unwrap(),
            [0; BLOCK]
        );
    }

    #[test]
    fn rejects_partial_unknown_and_wrong_address_traces() {
        let bytes = fixture(FUA);
        for len in [0, 511, 512, bytes.len() - 1] {
            assert!(replay(&bytes[..len], Policy::HonorFlush).is_err());
        }
        for index in [0, 8, 16, 24, 512, 520, 528, 536, 1024] {
            let mut invalid = bytes.clone();
            invalid[index] ^= 0x80;
            assert!(replay(&invalid[..], Policy::HonorFlush).is_err());
        }
    }
}
