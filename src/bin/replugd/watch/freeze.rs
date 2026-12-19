//! Preserve ownership across worker exits, but never transfer it to a new
//! user.slice if systemd destroys and recreates the cgroup.
use anyhow::{Result, ensure};
use std::{
    fs,
    io::{ErrorKind, Write},
    os::unix::fs::MetadataExt,
};

const CONTROL: &str = "/cg/user.slice/cgroup.freeze";
const OWNER: &str = "/freeze-owner";

fn owner() -> Result<Option<String>> {
    match fs::read_to_string(OWNER) {
        Ok(id) => Ok(Some(id)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub(super) fn request() -> Result<()> {
    if !fs::exists(CONTROL)? || fs::read_to_string(CONTROL)?.trim() != "0" {
        return Ok(());
    }
    let mut control = fs::OpenOptions::new().write(true).open(CONTROL)?;
    let id = control.metadata()?.ino().to_string();
    // Record intent before writing. An interrupted request is never proof
    // that a frozen cgroup belongs to us.
    fs::write("/freeze-pending", id)?;
    control.write_all(b"1")?;
    fs::rename("/freeze-pending", OWNER)?;
    Ok(())
}

pub(super) fn release() -> Result<()> {
    if fs::exists("/freeze-pending")? {
        ensure!(
            !fs::exists(CONTROL)? || fs::read_to_string(CONTROL)?.trim() == "0",
            "uncertain freeze ownership"
        );
        fs::remove_file("/freeze-pending")?;
    }
    if let Some(id) = owner()? {
        if fs::exists(CONTROL)? {
            let mut control = fs::OpenOptions::new().write(true).open(CONTROL)?;
            if control.metadata()?.ino().to_string() == id {
                control.write_all(b"0")?;
            }
        }
        fs::remove_file(OWNER)?;
    }
    Ok(())
}
