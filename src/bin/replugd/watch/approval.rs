//! Root-only, one-shot permission for one verified disk incarnation.
//! A restart, disappearance or failed check invalidates the outstanding ticket.
use super::Disk;
use anyhow::Result;
use std::{fs, io::ErrorKind, path::Path};

#[derive(Default)]
pub(super) struct Approval {
    ticket: Option<(u64, String)>,
}

impl Approval {
    pub fn cancel(&mut self, root: &Path) -> Result<()> {
        self.ticket = None;
        for name in ["pending", "approve"] {
            match fs::remove_file(root.join(name)) {
                Err(e) if e.kind() == ErrorKind::NotFound => (),
                result => result?,
            }
        }
        Ok(())
    }

    pub fn allowed(&mut self, root: &Path, disk: &Disk) -> Result<bool> {
        if let Some((seq, ticket)) = &self.ticket
            && disk.sequence == *seq
        {
            match fs::read_to_string(root.join("approve")) {
                Ok(value) if value.trim() == ticket => {
                    self.cancel(root)?;
                    return Ok(true);
                }
                Ok(_) => (),
                Err(e) if e.kind() == ErrorKind::NotFound => (),
                Err(e) => return Err(e.into()),
            }
        } else {
            self.cancel(root)?;
            let nonce = fs::read_to_string("/proc/sys/kernel/random/uuid")?;
            let ticket = format!("{}:{}:{}", disk.name, disk.sequence, nonce.trim());
            fs::write(root.join("pending.tmp"), format!("{ticket}\n"))?;
            fs::rename(root.join("pending.tmp"), root.join("pending"))?;
            self.ticket = Some((disk.sequence, ticket));
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cannot_replay_an_approval_after_replacement_or_restart() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut gate = Approval::default();
        let mut disk = Disk {
            name: "sda".into(),
            sequence: 1,
        };
        assert!(!gate.allowed(root, &disk).unwrap());
        let approve = || fs::copy(root.join("pending"), root.join("approve")).unwrap();
        approve();
        disk.sequence += 1;
        assert!(!gate.allowed(root, &disk).unwrap());
        approve();
        gate = Approval::default();
        assert!(!gate.allowed(root, &disk).unwrap());
        approve();
        assert!(gate.allowed(root, &disk).unwrap());
        assert!(!gate.allowed(root, &disk).unwrap());
    }
}
