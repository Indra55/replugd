//! Bounded replay of a serial direct-I/O experiment, QEMU blklogwrites v1.
//! The acknowledgement witness comes from the serial console, never the trace.
use anyhow::{Result, ensure};
use replugd::{BLOCK, DISK_BYTES, POWER_BLOCKS as N, POWER_SEED, POWER_SLOT, record};
use std::{fs::File, io::Read, os::unix::fs::FileExt, path::Path};

const SECTOR: usize = 512;
const MAGIC: u64 = 0x6a736677736872;
const FLUSH: u64 = 1;
const FUA: u64 = 2;
const OFFSET: u64 = (POWER_SLOT * BLOCK) as u64;
type Image = [[u8; BLOCK]; N];

pub fn generation(n: usize) -> Image {
    std::array::from_fn(|i| record(POWER_SEED, n * N + i + 1))
}

fn field(header: &[u8; SECTOR], index: usize) -> u64 {
    u64::from_le_bytes(header.as_chunks::<8>().0[index])
}

struct Cut {
    durable: Image,
    volatile: Image,
    lost_flush: Image,
}

fn replay(mut trace: impl Read, ack: &[Image]) -> Result<Cut> {
    let mut header = [0; SECTOR];
    trace.read_exact(&mut header)?;
    ensure!(
        field(&header, 0) == MAGIC && field(&header, 1) == 1 && field(&header, 3) == SECTOR as u64,
        "unexpected log format"
    );
    let entries = field(&header, 2);
    ensure!(
        (9..=32).contains(&entries) && ack.len() == 2,
        "invalid workload"
    );
    let mut cut = Cut {
        durable: [[0; BLOCK]; N],
        volatile: [[0; BLOCK]; N],
        lost_flush: [[0; BLOCK]; N],
    };
    let mut writes = 0;
    for _ in 0..entries {
        trace.read_exact(&mut header)?;
        let flags = field(&header, 2);
        ensure!(
            field(&header, 3) == 0 && flags & !(FLUSH | FUA) == 0,
            "unsupported entry"
        );
        if flags & FLUSH != 0 {
            cut.durable = cut.volatile;
            // Negative control drops the second generation's flush only.
            if writes <= N {
                cut.lost_flush = cut.volatile;
            }
        }
        let sectors = field(&header, 1);
        if sectors == 0 {
            ensure!(flags == FLUSH, "invalid empty entry");
            continue;
        }
        ensure!(writes < 3 * N, "extra write");
        let index = writes % N;
        if index == 0 && writes > 0 {
            ensure!(
                cut.durable == ack[writes / N - 1],
                "acknowledged generation missing"
            );
        }
        ensure!(
            field(&header, 0) == (OFFSET + (index * BLOCK) as u64) / SECTOR as u64
                && sectors == (BLOCK / SECTOR) as u64,
            "unexpected write range"
        );
        trace.read_exact(&mut cut.volatile[index])?;
        writes += 1;
        ensure!(
            cut.volatile[index] == record(POWER_SEED, writes),
            "unexpected data"
        );
        if flags & FUA != 0 {
            cut.durable[index] = cut.volatile[index];
            cut.lost_flush[index] = cut.volatile[index];
        }
    }
    ensure!(
        writes == 3 * N && trace.read(&mut [0])? == 0 && cut.durable == ack[1],
        "incomplete or unexpected trace"
    );
    Ok(cut)
}

fn check_interruptions(cut: &Cut, expected: &Image) -> Result<()> {
    // Persist just a sector prefix of an unsynced overwrite. Neither the
    // prior fsync nor queueing can make the interrupted block atomic.
    for i in 0..N {
        for bytes in (SECTOR..BLOCK).step_by(SECTOR) {
            let mut torn = cut.durable;
            torn[i][..bytes].copy_from_slice(&cut.volatile[i][..bytes]);
            ensure!(
                torn != *expected && torn[i] != cut.volatile[i],
                "undetected torn block"
            );
        }
    }
    Ok(())
}

pub fn reconstruct(root: &Path, ack: &[Image]) -> Result<()> {
    let cut = replay(File::open(root.join("trace.raw"))?, ack)?;
    ensure!(
        cut.lost_flush == ack[0] && cut.lost_flush != ack[1],
        "negative control did not lose sync"
    );
    check_interruptions(&cut, &ack[1])?;
    let recovered = File::create_new(root.join("cut.raw"))?;
    recovered.set_len(DISK_BYTES)?;
    recovered.write_all_at(cut.durable.as_flattened(), OFFSET)?;
    recovered.sync_all()?;
    println!("LAB lost flush and 21 torn overwrites detected");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(fua: bool) -> Vec<u8> {
        let mut out = Vec::new();
        let header = |a: u64, b: u64, c: u64, d: u64| {
            let mut bytes = [0; SECTOR];
            for (chunk, x) in bytes.chunks_mut(8).zip([a, b, c, d]) {
                chunk.copy_from_slice(&x.to_le_bytes());
            }
            bytes
        };
        out.extend(header(MAGIC, 1, if fua { 9 } else { 11 }, SECTOR as u64));
        for g in 0..3 {
            for (i, data) in generation(g).into_iter().enumerate() {
                out.extend(header(
                    OFFSET / 512 + i as u64 * 8,
                    8,
                    if fua && g < 2 { FUA } else { 0 },
                    0,
                ));
                out.extend(data);
            }
            if !fua && g < 2 {
                out.extend(header(0, 0, FLUSH, 0));
            }
        }
        out
    }

    #[test]
    fn flush_loss_torn_writes_and_independent_fua() {
        let ack = [generation(0), generation(1)];
        for fua in [true, false] {
            let cut = replay(&fixture(fua)[..], &ack).unwrap();
            assert_eq!(cut.lost_flush, ack[usize::from(fua)]);
            check_interruptions(&cut, &ack[1]).unwrap();
        }
    }

    #[test]
    fn rejects_extra_partial_unknown_and_wrong_address_traces_and_bad_ack() {
        let bytes = fixture(true);
        let mut ack = [generation(0), generation(1)];
        for len in [0, 511, 512, bytes.len() - 1] {
            assert!(replay(&bytes[..len], &ack).is_err());
        }
        for index in [0, 8, 16, 24, 512, 520, 528, 536, 1024] {
            let mut invalid = bytes.clone();
            invalid[index] ^= 0x80;
            assert!(replay(&invalid[..], &ack).is_err());
        }
        ack[0][1][13] ^= 1;
        assert!(replay(&bytes[..], &ack).is_err());
    }
}
