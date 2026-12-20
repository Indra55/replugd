//! A single direct-I/O writer with a new record and one overwritten slot per round.
use super::{exec, mount_id, storage};
use anyhow::{Context, Result, ensure};
use replugd::{BLOCK, Fault, Scenario, record};
use rustix::{
    fs::OFlags,
    mount::{MountFlags, UnmountFlags, mount, unmount},
};
use std::{
    fs::{self, File},
    os::unix::fs::{FileExt, OpenOptionsExt},
    process::Command,
    thread,
    time::{Duration, Instant},
};

#[repr(align(4096))]
struct Page([u8; BLOCK]);

pub(super) fn verify(file: &File, seed: u32, slot: usize, seq: usize) -> Result<()> {
    let mut page = Page([0; BLOCK]);
    file.read_exact_at(&mut page.0, (slot * BLOCK) as u64)?;
    ensure!(
        page.0 == record(seed, seq),
        "slot {slot}: expected record {seq}"
    );
    Ok(())
}

pub(super) fn put(file: &File, seed: u32, slot: usize, seq: usize) -> Result<()> {
    let page = Page(record(seed, seq));
    file.write_all_at(&page.0, (slot * BLOCK) as u64)?;
    Ok(())
}

fn sql(mode: &str, query: &str, readonly: bool) -> Result<String> {
    let mut command = Command::new("/sqlite3");
    command.args(["-batch", "-bail"]);
    if readonly {
        command.arg("-readonly");
    }
    let output = command.arg(format!("/mnt/{mode}.db")).arg(query).output()?;
    ensure!(
        output.status.success(),
        "SQLite {mode}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(String::from_utf8(output.stdout)?.trim().to_string())
}

fn commit(mode: &str, seq: usize) -> Result<()> {
    let query = format!(
        "PRAGMA journal_mode={mode}; PRAGMA synchronous=FULL;
        CREATE TABLE IF NOT EXISTS saved(id INTEGER PRIMARY KEY);
        BEGIN IMMEDIATE; INSERT INTO saved VALUES({seq}); COMMIT;"
    );
    ensure!(
        sql(mode, &query, false)? == mode,
        "SQLite journal mode mismatch"
    );
    Ok(())
}

fn commit_databases(seq: usize, wal_committed: bool) -> Result<()> {
    for mode in ["wal", "delete"] {
        if wal_committed && mode == "wal" {
            continue;
        }
        commit(mode, seq)?;
    }
    File::open("/mnt")?.sync_all()?;
    Ok(())
}

fn acknowledge(file: &File, seed: u32, seq: usize) -> Result<()> {
    let mut data = Page([0; BLOCK]);
    file.read_exact_at(&mut data.0, (seq * BLOCK) as u64)?;
    ensure!(data.0 == record(seed, seq), "acknowledged data mismatch");
    println!(
        "LAB synced {seq} {:08x}",
        crc32fast::hash(&data.0[..BLOCK - 4])
    );
    Ok(())
}

fn validate(file: &File, config: &Scenario) -> Result<()> {
    let count = config.faults.len();
    for seq in 0..=count {
        verify(file, config.seed, seq, seq)?;
    }
    verify(file, config.seed, count + 1, count)?;
    for mode in ["wal", "delete"] {
        let observed = sql(
            mode,
            "PRAGMA integrity_check; SELECT id FROM saved ORDER BY id;",
            true,
        )?;
        let mut expected = "ok".to_owned();
        for seq in 0..=count {
            expected.push_str(&format!("\n{seq}"));
        }
        ensure!(observed == expected, "SQLite {mode} failed: {observed}");
    }
    Ok(())
}

pub fn run(mut device: String, config: &Scenario) -> Result<()> {
    let id = storage::uuid(&device)?;
    ensure!(id != [0; 16], "test volume has no UUID");
    storage::create(&device)?;
    mount(storage::MAP, "/mnt", "ext4", MountFlags::empty(), None)?;
    let original = mount_id()?;
    let file = File::options()
        .read(true)
        .write(true)
        .custom_flags(OFlags::DIRECT.bits() as i32)
        .open("/mnt/records")?;
    let last = config.faults.len() + 1;
    put(&file, config.seed, 0, 0)?;
    put(&file, config.seed, last, 0)?;
    file.sync_all()?;
    commit_databases(0, false)?;
    acknowledge(&file, config.seed, 0)?;
    for (index, &fault) in config.faults.iter().enumerate() {
        let seq = index + 1;
        // Keep background journal traffic away from the measured operation.
        rustix::fs::syncfs(&file)?;
        storage::arm(&device, fault)?;
        device = thread::scope(|scope| -> Result<_> {
            let op = scope.spawn(|| -> Result<Duration> {
                let start = Instant::now();
                match fault {
                    Fault::Read => verify(&file, config.seed, index, index)?,
                    Fault::SqliteWal => commit("wal", seq)?,
                    Fault::Flush => {
                        put(&file, config.seed, seq, seq)?;
                        file.sync_data()?;
                    }
                    _ => put(&file, config.seed, seq, seq)?,
                }
                Ok(start.elapsed())
            });
            let path = storage::await_removal(&device, fault)
                .and_then(|()| storage::recover(id, fault))
                .inspect_err(|err| println!("LAB failed {err:#}"))?;
            let elapsed = op
                .join()
                .map_err(|_| anyhow::anyhow!("worker panicked"))??;
            ensure!(
                elapsed >= Duration::from_millis(config.outage_ms),
                "operation did not stall"
            );
            eprintln!("operation stalled {elapsed:?}");
            Ok(path)
        })?;
        ensure!(mount_id()? == original, "mount changed");
        if matches!(fault, Fault::Read | Fault::SqliteWal) {
            put(&file, config.seed, seq, seq)?;
        }
        commit_databases(seq, fault == Fault::SqliteWal)?;
        put(&file, config.seed, last, seq)?;
        file.sync_data()?;
        acknowledge(&file, config.seed, seq)?;
        if config.crash_after_sync && seq == config.faults.len() {
            // No orderly teardown, further writes or guest-side sync after the witness.
            loop {
                thread::park();
            }
        }
        verify(&file, config.seed, last, seq)?;
    }
    validate(&file, config)?;
    drop(file);
    unmount("/mnt", UnmountFlags::empty())?;
    println!("LAB unmounted");
    Ok(())
}

pub fn inspect(device: &str, config: &Scenario) -> Result<()> {
    if config.crash_after_sync {
        // EXT4_FEATURE_INCOMPAT_RECOVER in the primary superblock.
        let mut flags = [0; 4];
        File::open(device)?.read_exact_at(&mut flags, 1024 + 0x60)?;
        ensure!(
            u32::from_le_bytes(flags) & 4 != 0,
            "expected an unclean journal"
        );
        mount(device, "/mnt", "ext4", MountFlags::empty(), None)?;
        // A read-only SQLite connection can still need to create WAL and SHM files.
        // Allow that only on the recovery copy, before the offline check.
        validate(&File::open("/mnt/records")?, config)?;
        unmount("/mnt", UnmountFlags::empty())?;
        eprintln!("journal recovery mount completed on copy");
    }
    exec("/e2fsck", &["-fn", device]).context("offline filesystem check")?;
    mount(device, "/mnt", "ext4", MountFlags::RDONLY, Some(c"noload"))?;
    validate(&File::open("/mnt/records")?, config)?;
    unmount("/mnt", UnmountFlags::empty())?;
    println!("LAB verified");
    Ok(())
}

pub fn seed(config: &Scenario) -> Result<()> {
    // Existing allocated blocks keep the measured direct write within the file.
    fs::write(
        "/seed/records",
        vec![0x5a; (config.faults.len() + 2) * BLOCK],
    )?;
    Ok(())
}

pub fn power(device: &str) -> Result<()> {
    storage::create(device)?;
    let file = File::options()
        .read(true)
        .write(true)
        .custom_flags(OFlags::DIRECT.bits() as i32)
        .open(storage::MAP)?;
    for generation in 0..3 {
        let mut digest = crc32fast::Hasher::new();
        for index in 0..replugd::POWER_BLOCKS {
            let seq = generation * replugd::POWER_BLOCKS + index + 1;
            let slot = replugd::POWER_SLOT + index;
            put(&file, replugd::POWER_SEED, slot, seq)?;
            let mut page = Page([0; BLOCK]);
            file.read_exact_at(&mut page.0, (slot * BLOCK) as u64)?;
            digest.update(&page.0[..BLOCK - 4]);
        }
        if generation < 2 {
            file.sync_data()?;
            println!("LAB synced {generation} {:08x}", digest.finalize());
        }
    }
    println!("LAB volatile");
    loop {
        thread::park();
    }
}

pub fn inspect_power(device: &str) -> Result<()> {
    let file = File::open(device)?;
    for index in 0..replugd::POWER_BLOCKS {
        verify(
            &file,
            replugd::POWER_SEED,
            replugd::POWER_SLOT + index,
            replugd::POWER_BLOCKS + index + 1,
        )?;
    }
    println!("LAB durable generation verified");
    Ok(())
}
