//! Runs as PID 1 in the disposable VM. No disk argument is accepted.
#[path = "guest/root.rs"]
mod root;
#[path = "guest/storage.rs"]
mod storage;
#[path = "guest/workload.rs"]
mod workload;
use anyhow::{Context, Result, bail, ensure};
use replugd::{SECTORS, Scenario, lab};
use rustix::{
    fs::OFlags,
    mount::{MountFlags, mount},
};
use std::{
    fs::{self, File},
    io,
    os::unix::fs::{FileExt, OpenOptionsExt},
    path::Path,
    process::Command,
    thread,
    time::{Duration, Instant},
};

fn exec(program: &str, args: &[&str]) -> Result<()> {
    let status = Command::new(program)
        .args(args)
        .status()
        .with_context(|| format!("launch {program}"))?;
    ensure!(status.success(), "{program} {args:?} exited with {status}");
    Ok(())
}

fn dm(args: &[&str]) -> Result<()> {
    let mut options = vec!["--noudevsync", "--noudevrules"];
    options.extend(args);
    exec("/dmsetup", &options)
}

fn wait_until(mut ready: impl FnMut() -> bool) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(25);
    while !ready() {
        ensure!(Instant::now() < deadline, "device discovery timed out");
        thread::sleep(Duration::from_millis(25));
    }
    Ok(())
}

fn disk() -> Result<String> {
    wait_until(|| {
        ["sda", "sdb"]
            .iter()
            .any(|name| File::open(format!("/dev/{name}")).is_ok())
    })?;
    let devices = fs::read_dir("/sys/block")?
        .map(|entry| entry.map(|e| e.file_name()))
        .collect::<io::Result<Vec<_>>>()?;
    let mut disks = devices
        .iter()
        .filter_map(|entry| entry.to_str())
        .filter(|name| name.starts_with("sd"));
    let name = disks.next().context("missing USB disk")?;
    ensure!(
        disks.next().is_none() && matches!(name, "sda" | "sdb"),
        "ambiguous test disk"
    );
    let sys = fs::canonicalize(format!("/sys/block/{name}"))?;
    let usb = sys
        .ancestors()
        .any(|p| fs::read_to_string(p.join("serial")).is_ok_and(|s| s.trim() == "LAB0001"));
    ensure!(
        usb && fs::read_to_string(sys.join("size"))?.trim() == SECTORS.to_string()
            && fs::read_to_string(sys.join("queue/logical_block_size"))?.trim() == "512",
        "unexpected test disk"
    );
    let path = format!("/dev/{name}");
    eprintln!("verified emulated disk {path}");
    Ok(path)
}

fn table(path: &str) -> String {
    format!("0 {SECTORS} multipath 1 queue_if_no_path 0 1 1 round-robin 0 1 1 {path} 1")
}

#[repr(align(4096))]
struct Block([u8; 4096]);

fn check(file: &File, offset: u64) -> io::Result<bool> {
    let mut block = Block([0; 4096]);
    file.read_exact_at(&mut block.0, offset)?;
    Ok(block
        .0
        .iter()
        .all(|&byte| byte == (offset / 4096 + 1) as u8))
}

fn mount_id() -> Result<String> {
    let mounts = fs::read_to_string("/proc/self/mountinfo")?;
    let id = mounts
        .lines()
        .find(|line| line.split_whitespace().nth(4) == Some("/mnt"))
        .and_then(|line| line.split_whitespace().next())
        .context("missing test mount")?;
    Ok(id.to_owned())
}

fn experiment() -> Result<()> {
    for (kind, target) in [("devtmpfs", "/dev"), ("proc", "/proc"), ("sysfs", "/sys")] {
        mount(kind, target, kind, MountFlags::empty(), None)?;
    }
    let cmdline = fs::read_to_string("/proc/cmdline")?;
    let mode = cmdline
        .split_whitespace()
        .find_map(|arg| arg.strip_prefix("lab="))
        .context("missing lab mode")?;
    let config = match mode {
        "provision" | "root" | "inspect-root" | "control" | "multipath" | "power"
        | "inspect-power" => None,
        _ => Some(Scenario::load(mode.trim_start_matches("inspect-"))?),
    };
    let protected = mode == "multipath";
    for module in [
        "usb-storage",
        "dm-mod",
        "dm-delay",
        "dm-multipath",
        "dm-round-robin",
    ] {
        exec("/insmod", &[&format!("/{module}.ko.zst")])?;
    }
    let device = disk()?;
    ensure!(device == "/dev/sda", "unexpected initial disk");
    match mode {
        "provision" => return root::provision(&device),
        "root" => return root::boot(&device),
        "inspect-root" => return root::inspect(&device),
        _ => {}
    }
    if mode == "inspect-power" {
        return workload::inspect_power(&device);
    }
    if mode == "power" {
        return workload::power(&device);
    }
    if let Some(ref scenario) = config {
        if mode.starts_with("inspect-") {
            return workload::inspect(&device, scenario);
        }
        workload::seed(scenario)?;
    }
    fs::write(
        "/seed/data",
        [[1u8; 4096], [2u8; 4096], [3u8; 4096]].concat(),
    )?;
    exec(
        "/mke2fs",
        &["-q", "-t", "ext4", "-b", "4096", "-d", "/seed", &device],
    )?;
    if let Some(scenario) = config {
        return workload::run(device, &scenario);
    }
    let source = if protected {
        dm(&["create", "lab", "--table", &table(&device)])?;
        "/dev/dm-0"
    } else {
        &device
    };
    mount(source, "/mnt", "ext4", MountFlags::RDONLY, Some(c"noload"))?;
    let file = File::options()
        .read(true)
        .custom_flags(OFlags::DIRECT.bits() as i32)
        .open("/mnt/data")?;
    ensure!(check(&file, 0)?, "initial data mismatch");
    let original_mount = mount_id()?;
    println!("{}", lab::READY);
    wait_until(|| !Path::new("/sys/block/sda").exists())?;
    thread::scope(|scope| -> Result<()> {
        let reader = scope.spawn(|| {
            println!("{}", lab::REMOVED);
            let start = Instant::now();
            let result = check(&file, 4096);
            (result, start.elapsed())
        });
        let returned = disk()?;
        println!("{}", lab::RETURNED);
        if protected {
            ensure!(
                !reader.is_finished(),
                "read completed before path restoration"
            );
            dm(&["suspend", "--noflush", "lab"])?;
            dm(&["reload", "lab", "--table", &table(&returned)])?;
            dm(&["resume", "lab"])?;
        }
        let (result, elapsed) = reader
            .join()
            .map_err(|_| anyhow::anyhow!("reader panicked"))?;
        eprintln!("read elapsed {elapsed:?}");
        if protected {
            ensure!(mount_id()? == original_mount, "mount changed");
            ensure!(
                result? && elapsed >= Duration::from_secs(5) && check(&file, 8192)?,
                "missing stall or corrupt data"
            );
            println!("{}", lab::RECOVERED);
        } else if matches!(result, Err(ref e) if e.raw_os_error() == Some(rustix::io::Errno::IO.raw_os_error()))
        {
            println!("{}", lab::EXPECTED_EIO);
        } else {
            bail!("expected I/O failure, got {result:?}");
        }
        Ok(())
    })
}

fn main() {
    if std::process::id() != 1 {
        if let Some(role) = std::env::args().nth(1) {
            if let Err(err) = root::child(&role) {
                println!("LAB failed {err:#}");
                std::process::exit(2);
            }
            return;
        }
        eprintln!("guest is for VM init only");
        std::process::exit(2);
    }
    let result = if std::env::args().nth(1).as_deref() == Some("root-stage") {
        root::stage()
    } else {
        experiment()
    };
    if let Err(err) = result {
        println!("LAB failed {err:#}");
    }
    loop {
        thread::park();
    }
}
