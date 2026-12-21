//! A minimal USB-root guest. PID 1 switches to ext4, while a helper stays in RAM.
use super::{exec, storage, wait_until, workload};
use anyhow::{Result, bail, ensure};
use replugd::{Fault, lab};
use rustix::{
    fs::OFlags,
    mount::{MountFlags, UnmountFlags, mount, mount_bind, mount_remount, unmount},
};
use std::{
    env,
    fs::{self, File},
    os::unix::{
        fs::{MetadataExt, OpenOptionsExt},
        process::CommandExt,
    },
    path::Path,
    process::Command,
    thread,
    time::{Duration, Instant},
};

fn runtime(dir: &str) -> Result<()> {
    for entry in ["dev", "sys", "proc", "run", "lib64", "usr", "usr/lib"] {
        fs::create_dir(format!("{dir}/{entry}"))?;
    }
    for folder in ["lib64", "usr/lib"] {
        for entry in fs::read_dir(format!("/{folder}"))? {
            let input = entry?.path();
            fs::copy(&input, format!("{dir}{}", input.display()))?;
        }
    }
    fs::copy("/init", format!("{dir}/init"))?;
    Ok(())
}

pub fn provision(device: &str) -> Result<()> {
    runtime("/seed")?;
    fs::write("/seed/record", [1u8; 4096])?;
    exec(
        "/mke2fs",
        &["-q", "-t", "ext4", "-b", "4096", "-d", "/seed", device],
    )?;
    File::open(device)?.sync_all()?;
    println!("{}", lab::PROVISIONED);
    Ok(())
}

fn wait(path: &str) -> Result<()> {
    wait_until(|| Path::new(path).exists())
}

pub fn boot(device: &str) -> Result<()> {
    storage::create(device)?;
    mount(storage::MAP, "/mnt", "ext4", MountFlags::empty(), None)?;
    mount(
        "tmpfs",
        "/run",
        "tmpfs",
        MountFlags::empty(),
        Some(c"size=64m"),
    )?;
    runtime("/run")?;
    fs::copy("/dmsetup", "/run/dmsetup")?;
    for dir in ["dev", "sys", "proc"] {
        mount_bind(format!("/{dir}"), format!("/run/{dir}"))?;
    }
    fs::create_dir("/run/cg")?;
    mount("cgroup2", "/run/cg", "cgroup2", MountFlags::empty(), None)?;
    fs::create_dir("/run/cg/session")?;
    // The child outlives the initramfs and exits after the test. PID 1 is
    // replaced below. Do not wait for the helper before switching root.
    let _helper = Command::new("/run/init").arg("helper").spawn()?;
    wait("/run/ready")?;
    let err = Command::new("/switch_root")
        .args(["/mnt", "/init", "root-stage"])
        .exec();
    bail!("switch_root: {err}");
}

// A continuously changing value independent of the USB filesystem.
fn tick() -> Result<u64> {
    Ok(fs::metadata("/tick")?.len())
}

fn helper() -> Result<()> {
    rustix::process::chroot("/run")?;
    env::set_current_dir("/")?;
    let id = storage::uuid("/dev/sda")?;
    ensure!(id != [0; 16], "missing root UUID");
    fs::write("/ready", [])?;
    wait("/start")?;
    storage::arm("/dev/sda", Fault::Write)?;
    fs::write("/armed", [])?;
    storage::await_removal("/dev/sda", Fault::Write)?;
    let current = restore_session(id, 1)?;
    // Round two runs on the ordinary linear path. There is no delay target
    // and the recovery process receives no advance notice from the host.
    storage::absent(&current)?;
    println!("{}", lab::REMOVED);
    restore_session(id, 2)?;
    Ok(())
}

fn observe_freeze() -> Result<u64> {
    thread::sleep(Duration::from_millis(400));
    let events = fs::read_to_string("/cg/session/cgroup.events")?;
    ensure!(
        events.lines().any(|s| s == "frozen 1"),
        "session did not freeze during outage"
    );
    let before = tick()?;
    thread::sleep(Duration::from_millis(200));
    ensure!(tick()? == before, "heartbeat advanced while frozen");
    println!("{}", lab::FROZEN);
    Ok(before)
}

fn restore_session(id: [u8; 16], round: u8) -> Result<String> {
    fs::write("/cg/session/cgroup.freeze", "1")?;
    // Test instrumentation must never block path discovery.
    let observer = thread::spawn(observe_freeze);
    let path = storage::recover(id, Fault::Write)?;
    let before = observer
        .join()
        .map_err(|_| anyhow::anyhow!("freeze observer panicked"))??;
    wait(&format!("/synced-{round}"))?;
    ensure!(tick()? == before, "heartbeat advanced while frozen");
    fs::write("/cg/session/cgroup.freeze", "0")?;
    wait_until(|| tick().is_ok_and(|now| now > before))?;
    println!("{}", lab::THAWED);
    fs::write(format!("/done-{round}"), [])?;
    Ok(path)
}

fn session() -> Result<()> {
    fs::write("/run/cg/session/cgroup.procs", "0")?;
    let tick = File::create_new("/run/tick")?;
    for n in 1..=2000 {
        tick.set_len(n)?;
        thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

pub fn child(role: &str) -> Result<()> {
    ensure!(
        rustix::process::getppid().is_some_and(|pid| pid.as_raw_pid() == 1)
            && fs::read_to_string("/proc/cmdline")?
                .split_whitespace()
                .any(|p| p == "lab=root"),
        "guest child refused"
    );
    match role {
        "helper" => helper(),
        "session" => session(),
        _ => bail!("unknown guest role"),
    }
}

pub fn stage() -> Result<()> {
    let root = fs::metadata("/")?.dev();
    ensure!(
        root == fs::metadata(storage::MAP)?.rdev() && root == fs::metadata("/init")?.dev(),
        "unexpected root device"
    );
    let mut child = Command::new("/init").arg("session").spawn()?;
    wait_until(|| fs::metadata("/run/tick").is_ok_and(|m| m.len() >= 3))?;
    let file = File::options()
        .read(true)
        .write(true)
        .custom_flags(OFlags::DIRECT.bits() as i32)
        .open("/record")?;
    rustix::fs::syncfs(&file)?;
    println!("{}", lab::ROOT_MOUNTED);
    fs::write("/run/start", [])?;
    wait("/run/armed")?;
    let start = Instant::now();
    workload::put(&file, 934, 0, 1)?;
    file.sync_data()?;
    ensure!(
        start.elapsed() >= Duration::from_secs(5),
        "root write did not stall"
    );
    workload::verify(&file, 934, 0, 1)?;
    fs::write("/run/synced-1", [])?;
    wait("/run/done-1")?;
    println!("{}", lab::LIVE);
    live_writes(&file)?;
    fs::write("/run/synced-2", [])?;
    wait("/run/done-2")?;
    child.kill()?;
    child.wait()?;
    ensure!(fs::metadata("/")?.dev() == root, "root changed");
    drop(file);
    mount_remount("/", MountFlags::RDONLY, "")?;
    println!("{}", lab::ROOT_RECOVERED);
    Ok(())
}

fn live_writes(file: &File) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(20);
    for seq in 3.. {
        ensure!(
            Instant::now() < deadline,
            "no stall observed in live writes"
        );
        let start = Instant::now();
        workload::put(file, 934, 0, seq)?;
        file.sync_data()?;
        workload::verify(file, 934, 0, seq)?;
        if start.elapsed() >= Duration::from_secs(4) {
            eprintln!("live operation {seq} stalled {:?}", start.elapsed());
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    workload::put(file, 934, 0, 2)?;
    file.sync_data()?;
    workload::verify(file, 934, 0, 2)
}

pub fn inspect(device: &str) -> Result<()> {
    exec("/e2fsck", &["-fn", device])?;
    mount(device, "/mnt", "ext4", MountFlags::RDONLY, Some(c"noload"))?;
    workload::verify(&File::open("/mnt/record")?, 934, 0, 2)?;
    unmount("/mnt", UnmountFlags::empty())?;
    println!("{}", lab::ROOT_VERIFIED);
    Ok(())
}
