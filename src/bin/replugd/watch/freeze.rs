//! Record ownership across worker restarts. Never wait for tasks to freeze:
//! a task may be stuck in I/O that only this watcher can restore.
use anyhow::{Context, Result, ensure};
use std::{
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    os::unix::fs::MetadataExt,
    path::Path,
};

pub(super) struct Freezer<'a>(&'a Path);

pub(super) fn session() -> Freezer<'static> {
    Freezer(Path::new("/"))
}

impl Freezer<'_> {
    fn control(&self) -> Result<Option<(String, bool)>> {
        let mut file = match File::open(self.0.join("cg/user.slice/cgroup.freeze")) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            result => result?,
        };
        let mut value = String::new();
        file.read_to_string(&mut value)?;
        let id = file.metadata()?.ino().to_string();
        ensure!(matches!(value.trim(), "0" | "1"), "invalid freeze request");
        Ok(Some((id, value.trim() == "1")))
    }

    fn write(&self, id: &str, value: u8) -> Result<()> {
        let mut file = File::options()
            .write(true)
            .open(self.0.join("cg/user.slice/cgroup.freeze"))?;
        ensure!(file.metadata()?.ino().to_string() == id, "cgroup replaced");
        file.write_all(&[value])?;
        Ok(())
    }

    fn frozen(&self) -> Result<bool> {
        fs::read_to_string(self.0.join("cg/user.slice/cgroup.events"))?
            .lines()
            .find_map(|line| match line {
                "frozen 1" => Some(true),
                "frozen 0" => Some(false),
                _ => None,
            })
            .context("missing frozen event")
    }

    fn record(&self, name: &str) -> Result<Option<String>> {
        match fs::read_to_string(self.0.join(name)) {
            Ok(id) => Ok(Some(id)),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    pub fn request(&self) -> Result<&'static str> {
        let Some((id, requested)) = self.control()? else {
            return Ok("unavailable");
        };
        if requested {
            if self.record("freeze-pending")?.as_ref() == Some(&id) {
                anyhow::bail!("uncertain freeze ownership");
            }
            if self.record("freeze-owner")?.as_ref() != Some(&id) {
                return Ok("foreign");
            }
        } else {
            let pending = self.0.join("freeze-pending");
            fs::write(&pending, &id)?;
            self.write(&id, b'1')?;
            fs::rename(pending, self.0.join("freeze-owner"))?;
        }
        Ok(if self.frozen()? {
            "confirmed"
        } else {
            "requested"
        })
    }

    pub fn release(&self) -> Result<&'static str> {
        let control = self.control()?;
        if let Some(pending) = self.record("freeze-pending")? {
            ensure!(
                !matches!(&control, Some((id, true)) if id == &pending),
                "uncertain freeze ownership"
            );
            fs::remove_file(self.0.join("freeze-pending"))?;
        }
        if let Some(owner) = self.record("freeze-owner")? {
            if let Some((id, true)) = &control
                && *id == owner
            {
                self.write(id, b'0')?;
            }
            fs::remove_file(self.0.join("freeze-owner"))?;
        }
        Ok(match self.control()? {
            None => "unavailable",
            Some((_, true)) => "foreign",
            Some((_, false)) if self.frozen()? => "thawing",
            Some((_, false)) => "thawed",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn observes_completion_separately_from_control_writes() {
        let dir = tempfile::tempdir().unwrap();
        let freezer = Freezer(dir.path());
        let cg = dir.path().join("cg/user.slice");
        fs::create_dir_all(&cg).unwrap();
        let control = cg.join("cgroup.freeze");
        let events = cg.join("cgroup.events");
        assert_eq!(freezer.request().unwrap(), "unavailable");
        fs::write(&control, "0").unwrap();
        fs::write(&events, "populated 1\nfrozen 0\n").unwrap();
        assert_eq!(freezer.request().unwrap(), "requested");
        fs::write(&events, "invalid").unwrap();
        assert!(freezer.request().is_err());
        fs::write(&events, "frozen 1\n").unwrap();
        assert_eq!(freezer.request().unwrap(), "confirmed");
        assert_eq!(freezer.release().unwrap(), "thawing");
        assert_eq!(fs::read_to_string(&control).unwrap(), "0");
        fs::write(&events, "frozen 0").unwrap();
        assert_eq!(freezer.release().unwrap(), "thawed");
        assert!(!dir.path().join("freeze-owner").exists());
    }

    #[test]
    fn preserves_foreign_replaced_and_uncertain_freezes() {
        let dir = tempfile::tempdir().unwrap();
        let freezer = Freezer(dir.path());
        let cg = dir.path().join("cg/user.slice");
        fs::create_dir_all(&cg).unwrap();
        let control = cg.join("cgroup.freeze");
        fs::write(&control, "1").unwrap();
        assert_eq!(freezer.request().unwrap(), "foreign");
        fs::write(dir.path().join("freeze-owner"), "old").unwrap();
        assert_eq!(freezer.release().unwrap(), "foreign");
        fs::write(
            dir.path().join("freeze-pending"),
            control.metadata().unwrap().ino().to_string(),
        )
        .unwrap();
        assert!(freezer.release().is_err());
        assert_eq!(fs::read_to_string(control).unwrap(), "1");
    }
}
