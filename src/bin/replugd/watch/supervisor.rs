//! Stay in the initrd mount namespace. A service restart after switch_root
//! might need the missing USB disk to load the executable and its libraries.
use super::{DISK, Disk, INTERVAL, LINK, Profile, node, state};
use anyhow::{Result, ensure};
use rustix::process::{self, WaitOptions};
use serde::{Deserialize, Serialize};
use std::{env, fs, process::Command, thread, time::Duration};

#[derive(Serialize, Deserialize)]
pub(super) struct Session {
    parent: u32,
    pub profile: Profile,
    pub metadata: Vec<u8>,
    pub disk: Disk,
    pub link: String,
    pub link_id: String,
    maps: Vec<(String, String)>,
}

// Bind this session to the kernel objects created by the initrd. Device
// numbers and names alone can be reused if another program replaces a map.
fn map_sequence(name: &str) -> Result<String> {
    let dev = node(name)?;
    Ok(fs::read_to_string(format!(
        "/sys/class/block/{}/diskseq",
        dev.trim_start_matches("/dev/")
    ))?)
}

impl Session {
    pub fn check_maps(&self) -> Result<()> {
        for (name, seq) in &self.maps {
            ensure!(map_sequence(name)? == *seq, "map replaced: {name}");
        }
        Ok(())
    }
}

pub(crate) fn monitor() -> Result<()> {
    ensure!(
        process::geteuid().is_root(),
        "monitor requires the initrd supervisor"
    );
    let session: Session = serde_json::from_slice(&fs::read("/session.json")?)?;
    ensure!(
        process::getppid().is_some_and(|pid| pid.as_raw_pid() as u32 == session.parent),
        "missing initrd supervisor"
    );
    fs::write("/worker", std::process::id().to_string())?;
    super::watch(session, env::var_os("REPLUGD_RESTART").is_some())
}

pub(super) fn supervise(
    profile: Profile,
    disk: Disk,
    link: String,
    metadata: Vec<u8>,
) -> Result<()> {
    let name = link.trim_start_matches("/dev/");
    let link_id = fs::read_to_string(format!("/sys/class/block/{name}/dev"))?;
    let mut maps = Vec::new();
    for name in [LINK.to_owned(), DISK.to_owned()].into_iter().chain(
        profile
            .volumes
            .iter()
            .map(|v| format!("usbroot-{}", v.name)),
    ) {
        maps.push((name.clone(), map_sequence(&name)?));
    }
    let session = Session {
        parent: std::process::id(),
        profile,
        metadata,
        disk,
        link,
        link_id: link_id.trim().into(),
        maps,
    };
    fs::write("/session.json", serde_json::to_vec(&session)?)?;
    process::set_child_subreaper(Some(process::getpid()))?;
    super::report::start(session);
    let mut worker = Command::new("/usr/bin/replugd");
    worker.env_clear().arg("monitor");
    loop {
        let result = worker.status();
        state("waiting (watcher exited)");
        eprintln!("USB root watcher stopped: {result:?}");
        // A killed worker can leave a live dmsetup child. Do not race its
        // last ioctl by launching a replacement until it has also exited.
        loop {
            match process::wait(WaitOptions::empty()) {
                Err(rustix::io::Errno::CHILD) => break,
                Err(rustix::io::Errno::INTR) | Ok(_) => (),
                Err(_) => thread::sleep(INTERVAL),
            }
        }
        worker.env("REPLUGD_RESTART", "1");
        thread::sleep(Duration::from_secs(1));
    }
}
