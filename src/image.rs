//! Build a minimal initramfs from the running Arch kernel's matching userspace and modules.
use std::{
    collections::BTreeSet,
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use anyhow::{Context, Result, ensure};

pub fn build(dir: &Path) -> Result<PathBuf> {
    let release = fs::read_to_string("/proc/sys/kernel/osrelease")?;
    let kernel = Path::new("/usr/lib/modules").join(release.trim());
    let root = dir.join("root");
    fs::create_dir(&root)?;
    let mut entries = BTreeSet::new();
    for name in [
        "dev", "proc", "sys", "mnt", "run", "lib64", "usr", "usr/lib", "etc", "seed", "tmp",
    ] {
        fs::create_dir(root.join(name))?;
        entries.insert(name.to_owned());
    }
    let probe = std::env::current_exe()?.with_file_name("guest");
    fs::copy(probe, root.join("init")).context("build both binaries with cargo build --bins")?;
    entries.insert("init".into());

    // Only copy dependencies of known system utilities. No host configuration or home files.
    for tool in [
        "insmod",
        "mke2fs",
        "dmsetup",
        "e2fsck",
        "sqlite3",
        "switch_root",
    ] {
        let path = Path::new("/usr/bin").join(tool);
        fs::copy(&path, root.join(tool))?;
        entries.insert(tool.into());
        let output = Command::new("/usr/bin/ldd")
            .arg(path)
            .env_clear()
            .env("PATH", "/usr/bin")
            .output()?;
        ensure!(output.status.success(), "ldd failed for {tool}");
        for line in std::str::from_utf8(&output.stdout)?.lines() {
            let Some(lib) = line.split_whitespace().find(|p| p.starts_with('/')) else {
                continue;
            };
            let name = lib.trim_start_matches('/');
            ensure!(
                name.starts_with("usr/lib/") || name.starts_with("lib64/"),
                "unexpected library {lib}"
            );
            if entries.insert(name.to_owned()) {
                fs::copy(lib, root.join(name))?;
            }
        }
    }
    for module in [
        "usb/storage/usb-storage",
        "md/dm-mod",
        "md/dm-delay",
        "md/dm-multipath",
        "md/dm-round-robin",
    ] {
        let src = kernel.join(format!("kernel/drivers/{module}.ko.zst"));
        let name = src
            .file_name()
            .and_then(|s| s.to_str())
            .context("invalid module path")?;
        fs::copy(&src, root.join(name)).with_context(|| format!("missing {}", src.display()))?;
        entries.insert(name.into());
    }
    let mut cpio = Command::new("/usr/bin/cpio")
        .args(["--quiet", "-o", "-H", "newc", "--owner=0:0"])
        .current_dir(root)
        .stdin(Stdio::piped())
        .stdout(fs::File::create_new(dir.join("initrd"))?)
        .spawn()?;
    let mut input = cpio.stdin.take().context("cpio stdin")?;
    for name in entries {
        writeln!(input, "{name}")?;
    }
    drop(input);
    ensure!(cpio.wait()?.success(), "cpio failed");
    Ok(kernel.join("vmlinuz"))
}
