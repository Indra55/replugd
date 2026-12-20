//! Preserve ownership across worker exits, but never transfer it to a new
//! user.slice if systemd destroys and recreates the cgroup.
use anyhow::{Result, ensure};
use std::{
    fs,
    io::{ErrorKind, Write},
    os::unix::fs::MetadataExt,
    path::PathBuf,
};

const CONTROL: &str = "/cg/user.slice/cgroup.freeze";
const PENDING: &str = "/freeze-pending";
const OWNER: &str = "/freeze-owner";

/// The freeze control file and the two bookkeeping files that track who froze
/// it. The paths are injectable so the ownership logic can be unit-tested with
/// temporary files instead of a live cgroup.
struct Freezer {
    control: PathBuf,
    pending: PathBuf,
    owner: PathBuf,
}

impl Freezer {
    fn system() -> Self {
        Self {
            control: PathBuf::from(CONTROL),
            pending: PathBuf::from(PENDING),
            owner: PathBuf::from(OWNER),
        }
    }

    fn owner_id(&self) -> Result<Option<String>> {
        match fs::read_to_string(&self.owner) {
            Ok(id) => Ok(Some(id)),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    fn request(&self) -> Result<()> {
        if !fs::exists(&self.control)? || fs::read_to_string(&self.control)?.trim() != "0" {
            return Ok(());
        }
        let mut control = fs::OpenOptions::new().write(true).open(&self.control)?;
        let id = control.metadata()?.ino().to_string();
        // Record intent before writing. An interrupted request is never proof
        // that a frozen cgroup belongs to us.
        fs::write(&self.pending, id)?;
        control.write_all(b"1")?;
        fs::rename(&self.pending, &self.owner)?;
        Ok(())
    }

    fn release(&self) -> Result<()> {
        if fs::exists(&self.pending)? {
            ensure!(
                !fs::exists(&self.control)? || fs::read_to_string(&self.control)?.trim() == "0",
                "uncertain freeze ownership"
            );
            fs::remove_file(&self.pending)?;
        }
        if let Some(id) = self.owner_id()? {
            if fs::exists(&self.control)? {
                let mut control = fs::OpenOptions::new().write(true).open(&self.control)?;
                if control.metadata()?.ino().to_string() == id {
                    control.write_all(b"0")?;
                }
            }
            fs::remove_file(&self.owner)?;
        }
        Ok(())
    }
}

pub(super) fn request() -> Result<()> {
    Freezer::system().request()
}

pub(super) fn release() -> Result<()> {
    Freezer::system().release()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn freezer(dir: &std::path::Path) -> Freezer {
        Freezer {
            control: dir.join("cgroup.freeze"),
            pending: dir.join("freeze-pending"),
            owner: dir.join("freeze-owner"),
        }
    }

    // The control file is written without truncating, so a trailing newline
    // from the initial state can remain. Read it the way the code does.
    fn control_state(f: &Freezer) -> String {
        fs::read_to_string(&f.control).unwrap().trim().to_string()
    }

    #[test]
    fn request_freezes_an_unfrozen_cgroup_and_claims_it() {
        let dir = tempfile::tempdir().unwrap();
        let f = freezer(dir.path());
        fs::write(&f.control, "0\n").unwrap();
        f.request().unwrap();
        assert_eq!(control_state(&f), "1");
        let ino = fs::metadata(&f.control).unwrap().ino().to_string();
        assert_eq!(fs::read_to_string(&f.owner).unwrap(), ino);
        assert!(!f.pending.exists());
    }

    #[test]
    fn request_is_a_noop_when_already_frozen() {
        let dir = tempfile::tempdir().unwrap();
        let f = freezer(dir.path());
        fs::write(&f.control, "1\n").unwrap();
        f.request().unwrap();
        assert_eq!(control_state(&f), "1");
        assert!(!f.owner.exists());
        assert!(!f.pending.exists());
    }

    #[test]
    fn request_is_a_noop_when_the_control_file_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        let f = freezer(dir.path());
        f.request().unwrap();
        assert!(!f.control.exists());
        assert!(!f.owner.exists());
        assert!(!f.pending.exists());
    }

    #[test]
    fn release_thaws_and_forgets() {
        let dir = tempfile::tempdir().unwrap();
        let f = freezer(dir.path());
        fs::write(&f.control, "0\n").unwrap();
        f.request().unwrap();
        f.release().unwrap();
        assert_eq!(control_state(&f), "0");
        assert!(!f.owner.exists());
    }

    #[test]
    fn release_is_a_noop_without_ownership() {
        let dir = tempfile::tempdir().unwrap();
        let f = freezer(dir.path());
        fs::write(&f.control, "0\n").unwrap();
        f.release().unwrap();
        assert_eq!(control_state(&f), "0");
    }

    #[test]
    fn an_interrupted_request_leaves_an_uncertain_freeze() {
        // The watcher died after freezing and recording intent, but before
        // recording ownership. Release must refuse to guess.
        let dir = tempfile::tempdir().unwrap();
        let f = freezer(dir.path());
        fs::write(&f.control, "1\n").unwrap();
        fs::write(&f.pending, "12345").unwrap();
        let err = f.release().unwrap_err();
        assert!(err.to_string().contains("uncertain freeze ownership"));
        assert_eq!(control_state(&f), "1");
        assert!(f.pending.exists());
    }

    #[test]
    fn release_clears_a_pending_record_when_the_cgroup_is_not_frozen() {
        let dir = tempfile::tempdir().unwrap();
        let f = freezer(dir.path());
        fs::write(&f.control, "0\n").unwrap();
        fs::write(&f.pending, "12345").unwrap();
        f.release().unwrap();
        assert!(!f.pending.exists());
        assert_eq!(control_state(&f), "0");
    }

    #[test]
    fn release_does_not_thaw_a_recreated_cgroup() {
        // Ownership is tracked by inode. If the cgroup was destroyed and
        // recreated, the inode differs and the new freeze must be left alone.
        let dir = tempfile::tempdir().unwrap();
        let f = freezer(dir.path());
        fs::write(&f.control, "1\n").unwrap();
        let ino = fs::metadata(&f.control).unwrap().ino();
        fs::write(&f.owner, (ino + 1).to_string()).unwrap();
        f.release().unwrap();
        assert_eq!(control_state(&f), "1");
        assert!(!f.owner.exists());
    }

    #[test]
    fn release_forgets_ownership_when_the_cgroup_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        let f = freezer(dir.path());
        fs::write(&f.owner, "12345").unwrap();
        f.release().unwrap();
        assert!(!f.owner.exists());
        assert!(!f.control.exists());
    }
}
