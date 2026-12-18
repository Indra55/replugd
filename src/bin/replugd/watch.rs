//! The initrd owns setup. After switch_root everything used to reconnect
//! lives under /run, including dmsetup and its dynamic loader.
use super::profile::{Disk, Profile};
use anyhow::{Result, ensure};
use rustix::mount::mount_bind;
use std::{
    env, fs, os::unix::fs::DirBuilderExt, path::Path, process::Command, thread, time::Duration,
};

const LINK: &str = "usbroot-link";
const DISK: &str = "usbroot-disk";
const RUNTIME: &str = "/run/usb-root";
const FREEZE: &str = "/cg/user.slice/cgroup.freeze";
const INTERVAL: Duration = Duration::from_millis(150);

fn prepare() -> Result<()> {
    fs::DirBuilder::new().mode(0o700).create(RUNTIME)?;
    for file in fs::read_to_string("/etc/usb-root.runtime")?.lines() {
        let target = format!("{RUNTIME}{file}");
        fs::create_dir_all(Path::new(&target).parent().unwrap())?;
        fs::copy(file, target)?;
    }
    for (source, target) in [
        ("/dev", "dev"),
        ("/sys", "sys"),
        ("/proc", "proc"),
        ("/sys/fs/cgroup", "cg"),
    ] {
        let path = format!("{RUNTIME}/{target}");
        fs::create_dir(&path)?;
        mount_bind(source, path)?;
    }
    Ok(())
}

fn dm(args: &[&str]) -> Result<()> {
    let status = Command::new("/usr/bin/dmsetup")
        .env_clear()
        .arg("--noudevsync")
        .args(args)
        .status()?;
    ensure!(status.success(), "dmsetup {} failed", args[0]);
    Ok(())
}

fn linear(profile: &Profile, disk: &Disk) -> String {
    format!("0 {} linear /dev/{} 0", profile.sectors, disk.name)
}

fn node(name: &str) -> Result<String> {
    for entry in fs::read_dir("/sys/block")? {
        let entry = entry?;
        if fs::read_to_string(entry.path().join("dm/name")).is_ok_and(|s| s.trim() == name) {
            return Ok(format!("/dev/{}", entry.file_name().to_string_lossy()));
        }
    }
    anyhow::bail!("missing device-mapper node for {name}")
}

fn create(profile: &Profile, disk: &Disk) -> Result<String> {
    dm(&["create", LINK, "--table", &linear(profile, disk)])?;
    ensure!(
        disk.present(),
        "disk changed before activating the root map"
    );
    let link = node(LINK)?;
    let table = format!(
        "0 {} multipath 3 queue_if_no_path queue_mode bio 0 1 1 round-robin 0 1 1 {link} 1",
        profile.sectors
    );
    dm(&["create", DISK, "--table", &table])?;
    let mapped = node(DISK)?;
    // Publish root last. systemd can switch roots once it sees that device.
    let mut volumes = profile.volumes.iter().collect::<Vec<_>>();
    volumes.sort_by_key(|v| v.name == "root");
    for volume in volumes {
        let name = format!("usbroot-{}", volume.name);
        let table = format!("0 {} linear {mapped} {}", volume.sectors, volume.start);
        dm(&["create", &name, "--table", &table])?;
    }
    Ok(link)
}

fn state(message: &str) {
    // Diagnostics must never prevent a reconnect, even if /run is full.
    if let Err(error) =
        fs::write("/state.tmp", message).and_then(|_| fs::rename("/state.tmp", "/state"))
    {
        eprintln!("Cannot update USB root status: {error}");
    }
}

fn wait_disk(profile: &Profile, recovering: bool) -> Disk {
    let mut last_error = String::new();
    loop {
        match profile.candidate() {
            Ok(Some(disk)) => return disk,
            Ok(None) => (),
            Err(error) => {
                let reason = error.to_string();
                if reason != last_error {
                    if recovering {
                        state(&format!("waiting ({reason})"));
                    }
                    eprintln!("USB root verification pending: {error}");
                    last_error = reason;
                }
            }
        }
        thread::sleep(INTERVAL);
    }
}

fn reconnect(profile: &Profile, link: &str) -> Result<Disk> {
    loop {
        let disk = wait_disk(profile, true);
        let load = dm(&["reload", LINK, "--table", &linear(profile, &disk)]);
        if !disk.present() {
            // The inactive table has pinned a block device. A reused sdX
            // must never become active based on the previous disk's checks.
            if load.is_ok() {
                dm(&["clear", LINK])?;
            }
            continue;
        }
        load?;
        dm(&["suspend", "--noflush", LINK])?;
        dm(&["resume", LINK])?;
        dm(&["message", DISK, "0", "reinstate_path", link])?;
        if disk.present() {
            return Ok(disk);
        }
    }
}

pub fn run(profile: Profile) -> Result<()> {
    prepare()?;
    let mut disk = wait_disk(&profile, false);
    let link = create(&profile, &disk)?;
    rustix::process::chroot(RUNTIME)?;
    env::set_current_dir("/")?;
    loop {
        state("online");
        while disk.present() {
            thread::sleep(INTERVAL);
        }
        // Never thaw a session that was already frozen by someone else.
        let owned = fs::read_to_string(FREEZE).is_ok_and(|s| s.trim() == "0")
            && fs::write(FREEZE, "1").is_ok();
        state(if owned {
            "waiting (freeze requested)"
        } else {
            "waiting"
        });
        disk = match reconnect(&profile, &link) {
            Ok(device) => device,
            Err(error) => {
                state("recovery failed");
                return Err(error);
            }
        };
        if owned {
            fs::write(FREEZE, "0")?;
        }
    }
}
