// One manual USB-root recovery from a dedicated VT. Compile statically and
// run from /run. No subprocesses, logging services or persistent storage.
#![forbid(unsafe_code)]
use std::{
    fs,
    io::{self, IsTerminal},
    path::Path,
    thread,
    time::{Duration, Instant},
};

fn read(path: &str) -> String {
    fs::read_to_string(path)
        .unwrap_or_default()
        .trim()
        .to_owned()
}

fn pause() {
    thread::sleep(Duration::from_millis(100));
}

fn fresh(label: &str) -> bool {
    let status = read("/run/replugd/status");
    let Some((time, state)) = status.split_once(' ') else {
        return false;
    };
    let Ok(time) = time.parse::<u64>() else {
        return false;
    };
    let uptime = read("/proc/uptime");
    let Some(now) = uptime
        .split_whitespace()
        .next()
        .and_then(|s| s.replace('.', "").parse::<u64>().ok())
    else {
        return false;
    };
    state == label && now.checked_sub(time).is_some_and(|age| age < 500)
}

fn online() -> bool {
    read("/run/usb-root/state") == "online"
        && read("/sys/fs/cgroup/user.slice/cgroup.freeze") == "0"
        && read("/sys/fs/cgroup/user.slice/cgroup.events")
            .lines()
            .any(|line| line == "frozen 0")
        && fresh("healthy")
}

fn line() -> io::Result<String> {
    let mut s = String::new();
    if io::stdin().read_line(&mut s)? == 0 {
        return Err(io::Error::other("console input closed"));
    }
    Ok(s.trim().to_owned())
}

fn ticket_fields(ticket: &str) -> Option<(&str, u64, &str)> {
    let mut fields = ticket.split(':');
    let disk = fields.next()?;
    let seq = fields.next()?.parse().ok()?;
    let nonce = fields.next()?;
    if fields.next().is_some()
        || !disk.starts_with("sd")
        || disk.len() < 3
        || !disk.bytes().all(|b| b.is_ascii_lowercase())
        || nonce.len() != 36
        || !nonce.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
    {
        return None;
    }
    Some((disk, seq, &nonce[..4]))
}

fn pending() -> Option<String> {
    let ticket = read("/run/usb-root/pending");
    let (disk, seq, _) = ticket_fields(&ticket)?;
    if !read("/run/usb-root/state").contains("manual approval required")
        || !fresh("approval")
        || read(&format!("/sys/block/{disk}/diskseq")) != seq.to_string()
    {
        return None;
    }
    Some(ticket)
}

fn submit(ticket: &str, reply: &str) -> io::Result<bool> {
    if !ticket_fields(ticket).is_some_and(|(_, _, code)| code == reply)
        || pending().as_deref() != Some(ticket)
    {
        return Ok(false);
    }
    // The worker independently checks this exact one-use ticket again.
    fs::write("/run/usb-root/console.tmp", format!("{ticket}\n"))?;
    fs::rename("/run/usb-root/console.tmp", "/run/usb-root/approve")?;
    Ok(true)
}

fn diskseq(name: &str) -> Option<u64> {
    read(&format!("/sys/block/{name}/diskseq")).parse().ok()
}

fn recover(disk: &str, original: u64) -> io::Result<()> {
    let start = Instant::now();
    let mut last_warning = start;
    let mut sent = None;
    let mut saw_freeze = false;
    loop {
        pause();
        if !saw_freeze && read("/run/usb-root/freeze-state") == "confirmed" {
            saw_freeze = true;
            println!("Desktop freeze confirmed.");
        }
        if let Some(ticket) = pending() {
            if sent.as_ref() == Some(&ticket) {
                continue;
            }
            let (name, seq, code) = ticket_fields(&ticket).unwrap();
            println!("Candidate /dev/{name}, disk sequence {seq}. Keep the SSD connected.");
            println!("ONLY if you returned the same unchanged SSD, type {code} and press Enter.");
            println!("If unsure, leave it waiting. Never approve another drive.");
            let answer = line()?;
            if submit(&ticket, &answer)? {
                println!("Approval submitted. Waiting for the watcher and desktop.");
                sent = Some(ticket);
            } else {
                println!("No approval sent. Code or device changed.");
            }
        } else if let Some(ticket) = &sent {
            let (name, seq, _) = ticket_fields(ticket).unwrap();
            if online()
                && read("/run/usb-root/freeze-state") == "thawed"
                && diskseq(name) == Some(seq)
            {
                if seq == original || diskseq(disk) == Some(original) || !saw_freeze {
                    return Err(io::Error::other(
                        "online again, but full removal and freeze not confirmed",
                    ));
                }
                println!("RECOVERED. Disk sequence {original} -> {seq}. Desktop thawed.");
                return Ok(());
            }
        }
        if last_warning.elapsed() > Duration::from_secs(10) {
            println!("Still waiting. Keep the original SSD connected. No further unplug.");
            last_warning = Instant::now();
        }
    }
}

fn main() -> io::Result<()> {
    let disk = std::env::args()
        .nth(1)
        .ok_or_else(|| io::Error::other("missing disk"))?;
    if !io::stdin().is_terminal()
        || !io::stdout().is_terminal()
        || fs::read_link("/proc/self/fd/0")? != Path::new("/dev/tty9")
        || !read("/proc/self/cgroup").contains("::/system.slice/replugd-physical.service")
        || !std::env::current_exe()?.starts_with("/run/")
        || !online()
    {
        return Err(io::Error::other(format!(
            "isolation or protection failed: tty={:?} cgroup={} online={} active={}",
            fs::read_link("/proc/self/fd/0"),
            read("/proc/self/cgroup"),
            online(),
            read("/sys/class/tty/tty0/active")
        )));
    }
    let original = diskseq(&disk).ok_or_else(|| io::Error::other("missing backing disk"))?;
    println!("REPLUGD | ONE PHYSICAL SSD TRIAL | KEEP ATTACHED");
    println!("Desktop on Ctrl+Alt+F1. This test can hang or lose data.");
    println!("Save work first. Type ready and press Enter to arm, or Enter alone to cancel.");
    if line()? != "ready" {
        return Err(io::Error::other("cancelled"));
    }
    if read("/sys/class/tty/tty0/active") != "tty9"
        || !online()
        || diskseq(&disk) != Some(original)
        || Path::new("/run/usb-root/pending").exists()
        || Path::new("/run/usb-root/approve").exists()
    {
        return Err(io::Error::other("state changed before test"));
    }
    println!("UNPLUG the identified USB SSD ONCE now.");
    println!("Count 2 seconds, then plug the same SSD back into the same port.");
    println!("Reconnect even if this display stops updating. Do not touch other drives.");
    while diskseq(&disk) == Some(original) && online() {
        pause();
    }
    println!("RECONNECT the same unchanged SSD now if it is still out.");
    recover(&disk, original)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_watcher_ticket_syntax() {
        let id = "1234abcd-1234-1234-1234-123456789abc";
        assert_eq!(
            ticket_fields(&format!("sdc:42:{id}")),
            Some(("sdc", 42, "1234"))
        );
        for bad in ["sda:2:short", "sd/a:2:", "sd:2:", "sda:-1:", "sda:9:extra:"] {
            assert!(ticket_fields(&format!("{bad}{id}")).is_none());
        }
    }
}
