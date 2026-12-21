mod image;
mod power;
mod qmp;

use anyhow::{Context, Result, bail, ensure};
use replugd::{BLOCK, DISK_BYTES, Fault, Scenario, lab, record};
use std::{
    env,
    fs::File,
    io::{BufRead, BufReader, Read},
    os::unix::{fs::PermissionsExt, process::ExitStatusExt},
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

struct Vm(Child);
impl Drop for Vm {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn backend(mode: &str) -> &'static str {
    match mode {
        "inspect-crash" => "driver=raw,node-name=media,file.driver=file,file.filename=recovery.raw",
        "inspect-power" => "driver=raw,node-name=media,file.driver=file,file.filename=cut.raw",
        "power" => concat!(
            "driver=blklogwrites,node-name=media,file.driver=file,file.filename=disk.raw,",
            "log.driver=file,log.filename=trace.raw,log-super-update-interval=1,log-sector-size=512"
        ),
        _ => "driver=raw,node-name=media,file.driver=file,file.filename=disk.raw",
    }
}

fn qemu(mode: &str) -> Result<Command> {
    // Resolve local tools relative to target/{debug,release}/replugd-lab.
    let exe = env::current_exe()?;
    let local = exe.ancestors().nth(3).map(|dir| dir.join(".tools/usr"));
    let mut cmd = if let Some(local) = local.filter(|p| p.join("bin/qemu-system-x86_64").is_file())
    {
        let mut cmd = Command::new(local.join("bin/qemu-system-x86_64"));
        cmd.env_clear()
            .env("LD_LIBRARY_PATH", local.join("lib"))
            .arg("-L")
            .arg(local.join("share/qemu"));
        cmd
    } else {
        let mut cmd = Command::new("/usr/bin/qemu-system-x86_64");
        cmd.env_clear();
        cmd
    };
    cmd.args([
        "-nodefaults",
        "-no-user-config",
        "-no-reboot",
        "-display",
        "none",
        "-nic",
        "none",
        "-machine",
        "q35,accel=tcg",
        "-cpu",
        "max",
        "-m",
        "512M",
        "-smp",
        "2",
        "-qmp",
        "stdio",
        "-serial",
        "file:serial.log",
        "-device",
        "qemu-xhci,id=xhci",
        "-blockdev",
        backend(mode),
        "-blockdev",
        "driver=raw,node-name=decoy,file.driver=file,file.filename=decoy.raw",
    ]);
    Ok(cmd)
}

fn wait_for(vm: &mut Vm, log: &mut BufReader<File>, expected: &str) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(45);
    let mut line = String::new();
    loop {
        ensure!(
            Instant::now() < deadline,
            "guest timed out waiting for {expected}"
        );
        if log.read_line(&mut line)? == 0 {
            if vm.0.try_wait()?.is_some() {
                if !line.is_empty() {
                    eprintln!("partial guest output: {}", line.trim_end());
                }
                bail!("QEMU exited before {expected}");
            }
            thread::sleep(Duration::from_millis(25));
            continue;
        }
        if !line.ends_with('\n') {
            continue;
        }
        let msg = line.trim_end();
        if msg.starts_with("LAB ") {
            println!("{msg}");
            ensure!(msg == expected, "expected {expected}, got {msg}");
            return Ok(());
        }
        if !msg.is_empty() {
            eprintln!("guest: {msg}");
        }
        line.clear();
    }
}

struct Guest {
    vm: Vm,
    monitor: qmp::Monitor,
    log: BufReader<File>,
}

impl Guest {
    fn boot(root: &Path, kernel: &Path, mode: &str) -> Result<Self> {
        File::options()
            .write(true)
            .truncate(true)
            .open(root.join("serial.log"))?;
        let log = BufReader::new(File::open(root.join("serial.log"))?);
        let mut vm = Vm(qemu(mode)?
            .current_dir(root)
            .arg("-kernel")
            .arg(kernel)
            .args(["-initrd", "initrd", "-append"])
            .arg(format!(
                "console=ttyS0 quiet loglevel=3 panic=1 usb_storage.delay_use=0 lab={mode}"
            ))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .context("start QEMU")?);
        let mut monitor = qmp::Monitor::connect(
            vm.0.stdin.take().context("monitor stdin")?,
            vm.0.stdout.take().context("monitor stdout")?,
        )?;
        monitor.attach("media")?;
        Ok(Self { vm, monitor, log })
    }

    fn expect(&mut self, msg: &str) -> Result<()> {
        wait_for(&mut self.vm, &mut self.log, msg)
    }

    fn baseline(&mut self, mode: &str) -> Result<()> {
        self.expect(lab::READY)?;
        self.monitor.remove()?;
        self.expect(lab::REMOVED)?;
        thread::sleep(Duration::from_secs(5));
        self.monitor.attach("media")?;
        self.expect(lab::RETURNED)?;
        self.expect(if mode == "control" {
            lab::EXPECTED_EIO
        } else {
            lab::RECOVERED
        })
    }

    fn witness(&mut self, scenario: &Scenario, seq: usize) -> Result<()> {
        let crc = crc32fast::hash(&record(scenario.seed, seq)[..BLOCK - 4]);
        self.expect(&format!("LAB synced {seq} {crc:08x}"))
    }

    fn writable(&mut self, config: &Scenario) -> Result<()> {
        self.witness(config, 0)?;
        for (index, fault) in config.faults.iter().enumerate() {
            println!("round {} of {}: {fault:?}", index + 1, config.faults.len());
            self.expect(lab::PENDING)?;
            self.monitor.remove()?;
            self.expect(lab::REMOVED)?;
            thread::sleep(Duration::from_millis(config.outage_ms));
            if *fault == Fault::WrongDisk {
                self.monitor.attach("decoy")?;
                self.expect(lab::REJECTED)?;
                self.monitor.check_decoy()?;
                self.monitor.remove()?;
                self.expect(lab::CLEARED)?;
            }
            self.monitor.attach("media")?;
            if *fault == Fault::Flap {
                self.expect(lab::VERIFYING)?;
                self.monitor.remove()?;
                self.expect(lab::REMOVED_AGAIN)?;
                self.monitor.attach("media")?;
            }
            self.witness(config, index + 1)?;
        }
        if config.crash_after_sync {
            self.vm.0.kill()?;
            let status = self.vm.0.wait()?;
            ensure!(
                status.signal() == Some(9),
                "guest did not stop from SIGKILL"
            );
            println!("LAB guest killed after witnessed sync");
            Ok(())
        } else {
            self.expect(lab::UNMOUNTED)
        }
    }
}

fn verify_decoy(path: &Path) -> Result<()> {
    let mut disk = File::open(path)?;
    ensure!(disk.metadata()?.len() == DISK_BYTES, "decoy size changed");
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = disk.read(&mut buf)?;
        if n == 0 {
            return Ok(());
        }
        ensure!(buf[..n].iter().all(|&b| b == 0), "decoy contents changed");
    }
}

fn run(mode: &str) -> Result<()> {
    ensure!(!rustix::process::geteuid().is_root(), "run without sudo");
    let dir = tempfile::Builder::new()
        .prefix("usb-lab-")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")?;
    let root = dir.path();
    let kernel = image::build(root)?;
    for name in ["disk.raw", "decoy.raw"] {
        File::create_new(root.join(name))?.set_len(DISK_BYTES)?;
    }
    File::create_new(root.join("serial.log"))?;
    match mode {
        "root" => root_trial(root, &kernel)?,
        "power" => power_trial(root, &kernel)?,
        "control" | "multipath" => Guest::boot(root, &kernel, mode)?.baseline(mode)?,
        _ => {
            let config = Scenario::load(mode)?;
            ensure!(
                config.crash_after_sync == (mode == "crash"),
                "inconsistent crash scenario"
            );
            println!("scenario {mode} {config:?}");
            Guest::boot(root, &kernel, mode)?.writable(&config)?;
            if config.crash_after_sync {
                let mut source = File::open(root.join("disk.raw"))?;
                let mut copy = File::create_new(root.join("recovery.raw"))?;
                ensure!(
                    std::io::copy(&mut source, &mut copy)? == DISK_BYTES,
                    "incomplete recovery image"
                );
                copy.sync_all()?;
            }
            verify_decoy(&root.join("decoy.raw"))?;
            Guest::boot(root, &kernel, &format!("inspect-{mode}"))?.expect(lab::VERIFIED)?;
        }
    }
    dir.close()?;
    Ok(())
}

fn root_trial(root: &Path, kernel: &Path) -> Result<()> {
    Guest::boot(root, kernel, "provision")?.expect(lab::PROVISIONED)?;
    let mut session = Guest::boot(root, kernel, "root")?;
    session.expect(lab::ROOT_MOUNTED)?;
    for phase in [lab::PENDING, lab::LIVE] {
        session.expect(phase)?;
        if phase == lab::LIVE {
            thread::sleep(Duration::from_millis(350));
        }
        session.monitor.remove()?;
        session.expect(lab::REMOVED)?;
        let detached = Instant::now();
        session.expect(lab::FROZEN)?;
        thread::sleep(Duration::from_secs(5).saturating_sub(detached.elapsed()));
        session.monitor.attach("media")?;
        session.expect(lab::THAWED)?;
    }
    session.expect(lab::ROOT_RECOVERED)?;
    drop(session);
    Guest::boot(root, kernel, "inspect-root")?.expect(lab::ROOT_VERIFIED)?;
    Ok(())
}

fn power_trial(root: &Path, kernel: &Path) -> Result<()> {
    File::create_new(root.join("trace.raw"))?;
    let mut guest = Guest::boot(root, kernel, "power")?;
    guest.expect(lab::DURABLE)?;
    guest.expect(lab::VOLATILE)?;
    drop(guest);
    power::reconstruct(root)?;
    Guest::boot(root, kernel, "inspect-power")?.expect(lab::DURABLE_GENERATION_VERIFIED)
}

fn main() -> Result<()> {
    let args = env::args().skip(1).collect::<Vec<_>>();
    match args.as_slice() {
        [mode]
            if matches!(
                mode.as_str(),
                "control" | "multipath" | "writable" | "stress" | "crash" | "power" | "root"
            ) =>
        {
            run(mode)
        }
        _ => bail!("usage: replugd-lab <control|multipath|writable|stress|crash|power|root>"),
    }
}
