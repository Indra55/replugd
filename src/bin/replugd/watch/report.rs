//! Observe the worker from RAM. Only fixed labels and boot-relative times
//! cross the private runtime boundary. No observer controls mapper I/O.
use super::{INTERVAL, Session, node, publish};
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    io::Write,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    thread,
};

const PUBLIC: &str = "/run/replugd";
const STALE: u64 = 500; // centiseconds

pub(super) fn prepare() -> Result<()> {
    fs::create_dir(PUBLIC)?;
    fs::set_permissions(PUBLIC, fs::Permissions::from_mode(0o755))?;
    Ok(())
}

fn uptime() -> Result<u64> {
    let text = fs::read_to_string("/proc/uptime")?;
    Ok(text
        .split_whitespace()
        .next()
        .context("missing uptime")?
        .replace('.', "")
        .parse()?)
}

pub(super) fn progress(phase: &str) {
    if let Ok(now) = uptime() {
        publish("/progress", &format!("{now} {phase}\n"));
    }
}

// Keep one bounded set of timestamps, including retries, for the RAM probe.
pub(super) fn mark(event: &str) {
    if let Ok(now) = uptime() {
        publish(&format!("/{event}.cs"), &now.to_string());
    }
}

fn fresh(record: &str, now: u64) -> Option<&str> {
    let (time, label) = record.trim().split_once(' ')?;
    (now.checked_sub(time.parse().ok()?)? < STALE).then_some(label)
}

fn description(label: &str) -> &'static str {
    match label {
        "healthy" => "healthy - maps and mounts active. Keep the drive connected.",
        "unprotected" => "unprotected - keep the drive connected. Check boot, mounts and swap.",
        "waiting" => "waiting - reconnect only the original unchanged drive.",
        "approval" => "waiting - verify custody before approval at the recovery console.",
        "rejected" => "rejected - drive mismatch or ambiguity. Check media, do not approve.",
        "restoring" => "waiting - restoring paths. Keep the drive connected.",
        "verification-stalled" => {
            "failed - verification stalled. Keep media in place and inspect from RAM."
        }
        "mapper-stalled" => "failed - mapper stalled. Leave connected and inspect from RAM.",
        _ => "failed - watcher unavailable or stale. Keep connected and inspect from RAM.",
    }
}

pub(crate) fn status() {
    let record = fs::read_to_string(format!("{PUBLIC}/status"));
    let label = match &record {
        Err(e)
            if e.kind() == std::io::ErrorKind::NotFound
                && fs::read_to_string("/proc/cmdline")
                    .is_ok_and(|s| !s.split_whitespace().any(|a| a == "usbroot=1")) =>
        {
            "unprotected"
        }
        Ok(s) => uptime()
            .ok()
            .and_then(|now| fresh(s, now))
            .unwrap_or("failed"),
        _ => "failed",
    };
    println!("{}", description(label));
}

fn mounted(info: &str, point: &str, dev: &str) -> bool {
    let mut matches = info
        .lines()
        .map(|line| line.split_whitespace().take(6).collect::<Vec<_>>())
        .filter(|fields| fields.get(4) == Some(&point));
    matches!(matches.next().as_deref(), Some([_, _, id, "/", _, opts])
        if *id == dev && opts.split(',').any(|o| o == "rw"))
        && matches.next().is_none()
}

fn layer(node: &str, expected: Option<&str>) -> Result<String> {
    let sys = format!("/sys/class/block/{}", node.trim_start_matches("/dev/"));
    ensure!(
        fs::read_to_string(format!("{sys}/dm/suspended"))?.trim() == "0",
        "suspended"
    );
    let mut slaves = fs::read_dir(format!("{sys}/slaves"))?;
    let slave = slaves.next().context("missing backing device")??;
    ensure!(slaves.next().is_none(), "multiple backing devices");
    let name = format!("/dev/{}", slave.file_name().to_string_lossy());
    if let Some(expected) = expected {
        ensure!(name == expected, "mapper bypassed");
    }
    Ok(name)
}

fn protected(session: &Session) -> Result<()> {
    ensure!(!crate::has_disk_swap()?, "disk swap");
    // The watcher has private mounts. Observe the system manager instead.
    let info = fs::read_to_string("/proc/1/mountinfo")?;
    session.check_maps()?;
    let disk = node(super::DISK)?;
    layer(&disk, Some(&session.link))?;
    let raw = layer(&session.link, None)?;
    let raw = format!("/sys/class/block/{}", raw.trim_start_matches("/dev/"));
    ensure!(
        fs::read_to_string(format!("{raw}/queue/write_cache"))?.trim() == "write through",
        "volatile cache"
    );
    // A second mount of a physical partition also bypasses the queue.
    for entry in fs::read_dir(raw)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let part = entry.path();
        if part.join("partition").try_exists()? {
            let id = fs::read_to_string(part.join("dev"))?;
            ensure!(
                !info
                    .lines()
                    .any(|line| line.split_whitespace().nth(2) == Some(id.trim())),
                "raw mount"
            );
        }
    }
    for volume in &session.profile.volumes {
        let point = match volume.name.as_str() {
            "root" => "/",
            "home" => "/home",
            "boot" => "/boot",
            "efi" => "/boot/efi",
            _ => anyhow::bail!("unknown mount"),
        };
        let dev = node(&format!("usbroot-{}", volume.name))?;
        let sys = format!("/sys/class/block/{}", dev.trim_start_matches("/dev/"));
        let id = fs::read_to_string(format!("{sys}/dev"))?;
        ensure!(mounted(&info, point, id.trim()), "mount lost");
        layer(&dev, Some(&disk))?;
    }
    Ok(())
}

fn classify(state: &str, progress: &str, now: u64) -> &'static str {
    if fresh(progress, now).is_none() {
        return match progress.split_whitespace().nth(1) {
            Some("verify") => "verification-stalled",
            Some("mapper") => "mapper-stalled",
            _ => "failed",
        };
    }
    match state {
        "online" => "healthy",
        "waiting" | "waiting (rechecking maps)" | "degraded (path failed)" => "waiting",
        "waiting (watcher exited)" | "" => "failed",
        "waiting (thawing)" => "restoring",
        s if s.contains("manual approval required") => "approval",
        s if s.contains("dmsetup") || s.contains("thaw:") || s.contains("unavailable") => "failed",
        _ => "rejected",
    }
}

fn sample(session: &Session, previous: &mut String) -> Result<()> {
    let state = fs::read_to_string("/state")?;
    let progress = fs::read_to_string("/progress")?;
    let now = uptime()?;
    let mut label = classify(&state, &progress, now);
    if label == "healthy" {
        let detail = match protected(session) {
            Ok(()) => "protected".to_string(),
            Err(error) => {
                label = "unprotected";
                error.to_string()
            }
        };
        if *previous != detail {
            publish("/protection", &detail);
            *previous = detail;
        }
    }
    fs::write("/public/new", format!("{now} {label}\n"))?;
    fs::set_permissions("/public/new", fs::Permissions::from_mode(0o644))?;
    fs::rename("/public/new", "/public/status")?;
    Ok(())
}

fn indicator() {
    let mut last: &str = "";
    loop {
        let Ok(record) = fs::read_to_string("/public/status") else {
            thread::sleep(INTERVAL);
            continue;
        };
        let label = uptime()
            .ok()
            .and_then(|now| fresh(&record, now))
            .unwrap_or("failed");
        let line = match label {
            "healthy" => "",
            "unprotected" if last.is_empty() => "",
            "unprotected" => description(label),
            _ => description(label),
        };
        if line != last
            && let Ok(mut tty) = fs::OpenOptions::new()
                .write(true)
                .custom_flags(
                    (rustix::fs::OFlags::NONBLOCK | rustix::fs::OFlags::NOCTTY).bits() as i32,
                )
                .open("/dev/tty1")
            && write!(tty, "\r\x1b[2K{line}").is_ok()
        {
            last = line;
        }
        thread::sleep(INTERVAL);
    }
}

pub(super) fn start(session: Session) {
    // Kept separate so a broken console cannot stall reporting or recovery.
    // The disposable demo owns tty1 and delays its reconnect prompt.
    let demo = fs::read_to_string("/proc/cmdline")
        .is_ok_and(|line| line.split_whitespace().any(|arg| arg == "usbroot_demo=1"));
    if !demo {
        let _ = thread::Builder::new().spawn(indicator);
    }
    let _ = thread::Builder::new().spawn(move || {
        let mut previous = String::new();
        loop {
            let _ = sample(&session, &mut previous);
            thread::sleep(INTERVAL * 3);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_and_blocked_are_never_healthy() {
        assert_eq!(fresh("100 healthy", 599), Some("healthy"));
        for record in ["100 healthy", "bad", "700 healthy"] {
            assert_eq!(fresh(record, 600), None);
        }
        assert_eq!(classify("waiting", "100 verify", 101), "waiting");
        assert_eq!(
            classify("waiting", "100 verify", 600),
            "verification-stalled"
        );
        assert_eq!(classify("online", "100 mapper", 600), "mapper-stalled");
        assert_eq!(
            classify("waiting (GPT mismatch)", "100 verify", 101),
            "rejected"
        );
        assert_eq!(
            classify("waiting (manual approval required)", "100 verify", 101),
            "approval"
        );
        assert!(!description("private serial").contains("private"));
    }

    #[test]
    fn requires_unique_writable_mount_and_only_zram() {
        let line = "12 1 253:4 / /home rw,relatime - ext4 /dev/dm-4 rw\n";
        assert!(mounted(line, "/home", "253:4"));
        assert!(!mounted(line, "/", "253:4"));
        assert!(!mounted(line, "/home", "8:4"));
        assert!(!mounted(&line.repeat(2), "/home", "253:4"));
        assert!(!mounted(&line.replace("rw,", "ro,"), "/home", "253:4"));
        for dev in ["/swap", "/dev/sda1", "/dev/zram0-extra", "/dev/zram"] {
            assert!(crate::disk_swap(&format!("Filename Type\n{dev} partition")).unwrap());
        }
        assert!(!crate::disk_swap("Filename Type\n/dev/zram0 partition").unwrap());
    }
}
