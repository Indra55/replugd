//! Guest-only fault injection and path admission. No udev or system mounts.
use super::{disk, dm, wait_until};
use anyhow::{Context, Result, ensure};
use replugd::{DELAY_MS, Fault, SECTORS, lab};
use std::{
    fs::{self, File},
    os::unix::fs::FileExt,
    path::Path,
    process::Command,
    thread,
    time::{Duration, Instant},
};

pub const MAP: &str = "/dev/dm-1";
const LINK: &str = "/dev/dm-0";

// The primary ext4 superblock starts at offset 1024. The USB serial
// and capacity deliberately match those of the wrong-disk fixture.
pub fn uuid(device: &str) -> Result<[u8; 16]> {
    let mut id = [0; 16];
    File::open(device)?.read_exact_at(&mut id, 1024 + 104)?;
    Ok(id)
}

fn reload(name: &str, table: &str) -> Result<()> {
    dm(&["reload", name, "--table", table])?;
    activate(name)
}

fn activate(name: &str) -> Result<()> {
    dm(&["suspend", "--noflush", name])?;
    dm(&["resume", name])
}

fn normal(device: &str) -> String {
    format!("0 {SECTORS} linear {device} 0")
}

pub fn create(device: &str) -> Result<()> {
    dm(&["create", "link", "--table", &normal(device)])?;
    // A bio-based target can use the synthetic delay target as its path.
    dm(&[
        "create",
        "lab",
        "--table",
        &format!(
            "0 {SECTORS} multipath 3 queue_if_no_path queue_mode bio 0 1 1 round-robin 0 1 1 {LINK} 1"
        ),
    ])
}

pub fn arm(device: &str, fault: Fault) -> Result<()> {
    let (read, write, flush) = match fault {
        Fault::Read => (DELAY_MS, 0, 0),
        Fault::Flush | Fault::SqliteWal => (0, 0, DELAY_MS),
        Fault::WrongDisk | Fault::Write | Fault::Flap => (0, DELAY_MS, 0),
    };
    reload(
        "link",
        &format!("0 {SECTORS} delay {device} 0 {read} {device} 0 {write} {device} 0 {flush}"),
    )
}

fn delayed(fault: Fault) -> Result<bool> {
    let output = Command::new("/dmsetup").args(["status", "link"]).output()?;
    ensure!(output.status.success(), "cannot observe dm-delay");
    let status = std::str::from_utf8(&output.stdout)?;
    let fields: Vec<_> = status.split_whitespace().collect();
    ensure!(
        fields.len() == 6 && fields[2] == "delay",
        "unknown delay status {status}"
    );
    let index = match fault {
        Fault::Read => 3,
        Fault::Flush | Fault::SqliteWal => 5,
        _ => 4,
    };
    Ok(fields[index].parse::<u32>()? > 0)
}

pub(super) fn absent(device: &str) -> Result<()> {
    let sys = format!(
        "/sys/block/{}",
        device.strip_prefix("/dev/").context("invalid device")?
    );
    wait_until(|| !Path::new(&sys).exists())
}

pub fn await_removal(current: &str, fault: Fault) -> Result<()> {
    let deadline = Instant::now() + Duration::from_millis(DELAY_MS);
    while !delayed(fault)? {
        ensure!(Instant::now() < deadline, "missed delayed request");
        thread::sleep(Duration::from_millis(5));
    }
    println!("{}", lab::PENDING);
    absent(current)?;
    ensure!(delayed(fault)?, "request left delay before removal");
    println!("{}", lab::REMOVED);
    Ok(())
}

fn generation(path: &str) -> Result<u64> {
    let name = path.strip_prefix("/dev/").context("invalid candidate")?;
    Ok(fs::read_to_string(format!("/sys/block/{name}/diskseq"))?
        .trim()
        .parse()?)
}

pub fn recover(id: [u8; 16], fault: Fault) -> Result<String> {
    let mut inject_flap = fault == Fault::Flap;
    loop {
        let path = disk()?;
        let sequence = generation(&path)?;
        if uuid(&path)? != id {
            println!("{}", lab::REJECTED);
            absent(&path)?;
            println!("{}", lab::CLEARED);
            continue;
        }

        // After reload the inactive table holds the underlying disk. If the
        // name was reused between verification and reload, never activate it.
        dm(&["reload", "link", "--table", &normal(&path)])?;
        if inject_flap {
            println!("{}", lab::VERIFYING);
            absent(&path)?;
            inject_flap = false;
        }
        if generation(&path).ok() != Some(sequence) {
            dm(&["clear", "link"])?;
            println!("{}", lab::REMOVED_AGAIN);
            continue;
        }
        activate("link")?;
        dm(&["message", "lab", "0", "reinstate_path", LINK])?;
        return Ok(path);
    }
}
