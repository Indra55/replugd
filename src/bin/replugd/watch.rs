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
const PATH_CHECK_TICKS: usize = 6;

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
        disk.present()?,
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

fn wait_disk(profile: &Profile, recovering: Option<&str>) -> Disk {
    let mut last_error = String::new();
    loop {
        match profile.candidate() {
            Ok(Some(disk)) => return disk,
            Ok(None) => (),
            Err(error) => {
                let reason = error.to_string();
                if reason != last_error {
                    if let Some(status) = recovering {
                        state(&format!("{status} ({reason})"));
                    }
                    eprintln!("USB root verification pending: {error}");
                    last_error = reason;
                }
            }
        }
        thread::sleep(INTERVAL);
    }
}

// Only accept the single group and single round-robin path created above.
// The group and path have separate status flags. Only the latter tracks failure.
fn path_active(status: &str, expected: &str) -> Result<bool> {
    let fields: Vec<_> = status.split_whitespace().collect();
    let ["0", _, "multipath", "2", _, _, "0", "1", "1", group @ ..] = fields.as_slice() else {
        anyhow::bail!("unexpected multipath status");
    };
    let ["A" | "E", "0", "1", "0", dev, flag, _] = group else {
        anyhow::bail!("unexpected multipath group");
    };
    ensure!(*dev == expected, "unexpected multipath device");
    match *flag {
        "A" => Ok(true),
        "F" => Ok(false),
        _ => anyhow::bail!("unknown path state"),
    }
}

fn active(link_id: &str) -> Result<bool> {
    let output = Command::new("/usr/bin/dmsetup")
        .env_clear()
        .args(["--noudevsync", "--noflush", "status", DISK])
        .output()?;
    ensure!(output.status.success(), "dmsetup status failed");
    path_active(std::str::from_utf8(&output.stdout)?, link_id)
}

enum Health {
    Online,
    Removed,
    Failed,
    Unknown(&'static str),
}

fn health(disk: &Disk, link_id: &str) -> Health {
    // Recheck diskseq after the subprocess, in case USB changed under it.
    let path = active(link_id);
    match disk.present() {
        Ok(false) => Health::Removed,
        Err(_) => Health::Unknown("degraded (disk sequence unavailable)"),
        Ok(true) => match path {
            Ok(true) => Health::Online,
            Ok(false) => Health::Failed,
            Err(_) => Health::Unknown("degraded (path status unavailable)"),
        },
    }
}

fn reconnect(profile: &Profile, link: &str, disk: &mut Disk, reason: &str) -> Result<()> {
    let candidate = wait_disk(profile, Some(reason));
    // A path failure alone needs no table swap. In either case wait_disk
    // has rechecked the profile, including the on-disk identifiers.
    if candidate != *disk {
        let load = dm(&["reload", LINK, "--table", &linear(profile, &candidate)]);
        if !matches!(candidate.present(), Ok(true)) {
            // Never activate a pinned device after reuse or an uncertain read.
            if load.is_ok() {
                dm(&["clear", LINK])?;
            }
            return Ok(());
        }
        load?;
        dm(&["suspend", "--noflush", LINK])?;
        dm(&["resume", LINK])?;
        *disk = candidate;
    }
    if matches!(disk.present(), Ok(true)) {
        dm(&["message", DISK, "0", "reinstate_path", link])?;
    }
    Ok(())
}

pub fn run(profile: Profile) -> Result<()> {
    prepare()?;
    let mut disk = wait_disk(&profile, None);
    let link = create(&profile, &disk)?;
    let name = link.trim_start_matches("/dev/");
    let link_id = fs::read_to_string(format!("/sys/class/block/{name}/dev"))?;
    rustix::process::chroot(RUNTIME)?;
    env::set_current_dir("/")?;
    let mut owned = false;
    let mut last_state = "";
    loop {
        let status = health(&disk, link_id.trim());
        let message = match status {
            Health::Online => {
                // A successful reinstate command alone is insufficient to thaw.
                if owned {
                    fs::write(FREEZE, "0")?;
                    owned = false;
                }
                "online"
            }
            Health::Unknown(message) => message,
            Health::Failed => "degraded (path failed)",
            Health::Removed => "waiting",
        };
        if last_state != message {
            state(message);
            last_state = message;
        }
        match status {
            Health::Online => {
                // Check removal frequently without starting dmsetup on every tick.
                for _ in 0..PATH_CHECK_TICKS {
                    thread::sleep(INTERVAL);
                    if !matches!(disk.present(), Ok(true)) {
                        break;
                    }
                }
            }
            Health::Unknown(_) => thread::sleep(INTERVAL),
            Health::Removed | Health::Failed => {
                // Never thaw a session that was already frozen by someone else.
                if !owned {
                    owned = fs::read_to_string(FREEZE).is_ok_and(|s| s.trim() == "0")
                        && fs::write(FREEZE, "1").is_ok();
                }
                if let Err(error) = reconnect(&profile, &link, &mut disk, message) {
                    state("recovery failed");
                    return Err(error);
                }
                thread::sleep(INTERVAL);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::path_active;

    #[test]
    fn checks_the_expected_path_independently_of_group_state() {
        let up = "0 524288 multipath 2 0 0 0 1 1 A 0 1 0 253:0 A 0";
        let down = "0 524288 multipath 2 0 0 0 1 1 E 0 1 0 253:0 F 1";
        assert!(path_active(up, "253:0").unwrap());
        assert!(!path_active(down, "253:0").unwrap());
        assert!(path_active(up, "253:1").is_err());
        assert!(path_active("253:0 A", "253:0").is_err());
        assert!(path_active(&up.replace("253:0 A", "253:0 X"), "253:0").is_err());
        assert!(!path_active(&down.replace("E 0", "A 0"), "253:0").unwrap());
        assert!(path_active(&format!("{up}\n{up}"), "253:0").is_err());
    }
}
