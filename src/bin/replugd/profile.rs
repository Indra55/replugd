//! Enrollment is read-only. Reconnection uses sysfs and on-disk identifiers,
//! independent of udev's database and /dev/sdX names.
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::{self, File},
    os::unix::fs::FileExt,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    #[serde(default)]
    pub exclusive_custody: bool,
    // Sizes and partition starts remain in kernel 512-byte units on 4Kn.
    #[serde(default = "legacy_sector")]
    pub logical_block_size: u64,
    pub serial: String,
    pub gpt: String,
    pub sectors: u64,
    pub volumes: Vec<Volume>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Volume {
    pub name: String,
    number: u32,
    pub start: u64,
    pub sectors: u64,
    uuid: String,
}

fn legacy_sector() -> u64 {
    512
}

fn value(path: impl AsRef<Path>) -> Result<String> {
    Ok(fs::read_to_string(path.as_ref())
        .with_context(|| format!("reading {}", path.as_ref().display()))?
        .trim()
        .to_string())
}

fn usb_serial(disk: &Path) -> Result<String> {
    for parent in disk.canonicalize()?.ancestors() {
        if parent.join("idVendor").is_file() && parent.join("idProduct").is_file() {
            return value(parent.join("serial"));
        }
    }
    bail!("expected a USB disk with an enclosure serial")
}

fn property(dev: &str, key: &str) -> Result<String> {
    let prefix = format!("E:{key}=");
    value(format!("/run/udev/data/b{dev}"))?
        .lines()
        .find_map(|line| line.strip_prefix(&prefix).map(str::to_owned))
        .with_context(|| format!("missing udev {key} for {dev}"))
}

fn guid(mut id: [u8; 16], gpt: bool) -> String {
    if gpt {
        id[..4].reverse();
        id[4..6].reverse();
        id[6..8].reverse();
    }
    let mut result = String::new();
    for (i, byte) in id.iter().enumerate() {
        if matches!(i, 4 | 6 | 8 | 10) {
            result.push('-');
        }
        result.push_str(&format!("{byte:02x}"));
    }
    result
}

fn valid_guid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                c == b'-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
        && s != "00000000-0000-0000-0000-000000000000"
}

impl Profile {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            !self.serial.is_empty()
                && self.serial.len() <= 128
                && self
                    .serial
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c)),
            "missing or unsupported USB serial"
        );
        ensure!(
            valid_guid(&self.gpt) && self.sectors <= u64::MAX / 512,
            "invalid GPT identifier or capacity"
        );
        ensure!(
            matches!(self.logical_block_size, 512 | 4096),
            "unsupported logical sector"
        );
        let scale = self.logical_block_size / 512;
        ensure!(self.sectors.is_multiple_of(scale), "unaligned disk");
        let mut names = HashSet::new();
        let mut numbers = HashSet::new();
        let mut ids = HashSet::new();
        for (i, v) in self.volumes.iter().enumerate() {
            ensure!(
                matches!(v.name.as_str(), "root" | "home" | "boot" | "efi")
                    && names.insert(&v.name)
                    && numbers.insert(v.number)
                    && v.number > 0,
                "invalid or duplicate volume"
            );
            let end = v
                .start
                .checked_add(v.sectors)
                .context("partition overflow")?;
            ensure!(
                v.start.is_multiple_of(scale)
                    && v.sectors.is_multiple_of(scale)
                    && v.start >= 2 * scale + 32
                    && v.sectors >= 2048
                    && end <= self.sectors.saturating_sub(scale + 32),
                "invalid partition range"
            );
            ensure!(
                self.volumes[..i]
                    .iter()
                    .all(|p| end <= p.start || v.start >= p.start + p.sectors),
                "partitions overlap"
            );
            let valid = if v.name == "efi" {
                v.uuid.len() == 9
                    && v.uuid.bytes().enumerate().all(|(i, c)| {
                        if i == 4 {
                            c == b'-'
                        } else {
                            c.is_ascii_hexdigit()
                        }
                    })
            } else {
                valid_guid(&v.uuid)
            };
            ensure!(
                valid && ids.insert(v.uuid.to_lowercase()),
                "invalid or duplicate filesystem ID"
            );
        }
        ensure!(
            self.volumes.iter().any(|v| v.name == "root"),
            "no root volume"
        );
        if scale == 8 {
            ensure!(
                names.len() == 2 && self.volumes.iter().any(|v| v.name == "home"),
                "4Kn requires the tested root and home layout"
            );
        }
        Ok(())
    }

    pub fn discover() -> Result<(Self, PathBuf)> {
        let info = fs::read_to_string("/proc/self/mountinfo")?;
        let mut volumes = Vec::new();
        let mut parent = None;
        for (mount, name) in [
            ("/", "root"),
            ("/home", "home"),
            ("/boot", "boot"),
            ("/boot/efi", "efi"),
        ] {
            let Some(dev) = info
                .lines()
                .find(|s| s.split_whitespace().nth(4) == Some(mount))
                .and_then(|s| s.split_whitespace().nth(2))
            else {
                continue;
            };
            let part = fs::canonicalize(format!("/sys/dev/block/{dev}"))?;
            let disk = part.parent().context("no parent disk")?;
            ensure!(
                parent.get_or_insert(disk.to_path_buf()) == disk,
                "{mount} is on a different disk"
            );
            ensure!(
                property(dev, "ID_FS_TYPE")? == if name == "efi" { "vfat" } else { "ext4" },
                "unsupported filesystem at {mount}"
            );
            volumes.push(Volume {
                name: name.into(),
                number: value(part.join("partition"))?.parse()?,
                start: value(part.join("start"))?.parse()?,
                sectors: value(part.join("size"))?.parse()?,
                uuid: property(dev, "ID_FS_UUID")?,
            });
        }
        let disk = parent.context("no root partition")?;
        let dev = value(disk.join("dev"))?;
        ensure!(
            property(&dev, "ID_PART_TABLE_TYPE")? == "gpt",
            "requires GPT"
        );
        let profile = Self {
            exclusive_custody: false,
            logical_block_size: value(disk.join("queue/logical_block_size"))?.parse()?,
            serial: usb_serial(&disk)?,
            gpt: property(&dev, "ID_PART_TABLE_UUID")?,
            sectors: value(disk.join("size"))?.parse()?,
            volumes,
        };
        profile.validate()?;
        Ok((profile, disk))
    }

    fn matches(&self, path: &Path, disk: &str) -> Result<Vec<u8>> {
        ensure!(
            usb_serial(path)? == self.serial
                && value(path.join("size"))? == self.sectors.to_string(),
            "wrong disk"
        );
        ensure!(
            value(path.join("queue/logical_block_size"))? == self.logical_block_size.to_string()
                && value(path.join("queue/write_cache"))? == "write through",
            "unsupported sector size or volatile cache"
        );
        let file = File::open(format!("/dev/{disk}"))?;
        // LBA 1 contains the GPT header. Retain the first 16 KiB of entries.
        let logical = self.logical_block_size as usize;
        let mut metadata = vec![0; 2 * logical + 16384];
        file.read_exact_at(&mut metadata, 0)?;
        let sector = &metadata[logical..logical + 512];
        ensure!(
            &sector[..8] == b"EFI PART"
                && guid(sector[56..72].try_into()?, true).eq_ignore_ascii_case(&self.gpt),
            "GPT mismatch"
        );
        let mut sector = [0; 512];
        for v in &self.volumes {
            let sys = path.join(format!("{disk}{}", v.number));
            ensure!(
                value(sys.join("start"))? == v.start.to_string()
                    && value(sys.join("size"))? == v.sectors.to_string(),
                "partition mismatch"
            );
            let id = if v.name == "efi" {
                file.read_exact_at(&mut sector, v.start * 512)?;
                let offset = if sector[22..24] == [0, 0] { 67 } else { 39 };
                let serial = u32::from_le_bytes(sector[offset..offset + 4].try_into()?);
                format!("{:04X}-{:04X}", serial >> 16, serial & 65535)
            } else {
                file.read_exact_at(&mut sector, v.start * 512 + 1024)?;
                ensure!(sector[56..58] == [0x53, 0xef], "missing ext4 signature");
                guid(sector[104..120].try_into()?, false)
            };
            ensure!(
                id.eq_ignore_ascii_case(&v.uuid),
                "{} filesystem mismatch",
                v.name
            );
        }
        Ok(metadata)
    }

    pub fn unique_disk(&self) -> Result<Option<Disk>> {
        let mut found = None;
        for item in fs::read_dir("/sys/block")? {
            let item = item?;
            let name = item.file_name().to_string_lossy().into_owned();
            if !name.starts_with("sd")
                || usb_serial(&item.path()).as_deref().ok() != Some(self.serial.as_str())
            {
                continue;
            }
            if found.is_some() {
                bail!("ambiguous USB identity");
            }
            let disk = Disk {
                name,
                sequence: value(item.path().join("diskseq"))?.parse()?,
            };
            found = Some(disk);
        }
        Ok(found)
    }

    pub fn candidate(&self) -> Result<Option<(Disk, Vec<u8>)>> {
        let Some(disk) = self.unique_disk()? else {
            return Ok(None);
        };
        let metadata = self.candidate_for(&disk)?;
        Ok(Some((disk, metadata)))
    }

    pub fn candidate_for(&self, disk: &Disk) -> Result<Vec<u8>> {
        let metadata = self.matches(&Path::new("/sys/block").join(&disk.name), &disk.name)?;
        self.check_unique(disk)?;
        Ok(metadata)
    }

    pub fn check_unique(&self, disk: &Disk) -> Result<()> {
        ensure!(
            self.unique_disk()?.as_ref() == Some(disk),
            "disk changed during verification"
        );
        Ok(())
    }
}

#[derive(PartialEq, Eq, Serialize, Deserialize)]
pub struct Disk {
    pub name: String,
    pub sequence: u64,
}
impl Disk {
    pub fn present(&self) -> Result<bool> {
        self.present_at(&Path::new("/sys/block").join(&self.name))
    }

    fn present_at(&self, device: &Path) -> Result<bool> {
        match fs::read_to_string(device.join("diskseq")) {
            Ok(seq) => Ok(seq.trim().parse::<u64>()? == self.sequence),
            // A missing attribute on a visible disk is an observation failure.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && !device.try_exists()? => {
                Ok(false)
            }
            Err(e) => Err(e.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Profile {
        serde_json::from_str(include_str!("../../../arch/test/profile.json")).unwrap()
    }

    #[test]
    fn distinguishes_removal_and_reuse_from_unreadable_diskseq() {
        let dir = tempfile::tempdir().unwrap();
        let device = dir.path().join("sda");
        let disk = Disk {
            name: "sda".into(),
            sequence: 7,
        };
        assert!(!disk.present_at(&device).unwrap());
        fs::create_dir(&device).unwrap();
        assert!(disk.present_at(&device).is_err());
        let seq = device.join("diskseq");
        fs::write(&seq, "invalid").unwrap();
        assert!(disk.present_at(&device).is_err());
        fs::write(&seq, "7\n").unwrap();
        assert!(disk.present_at(&device).unwrap());
        fs::write(&seq, "8\n").unwrap();
        assert!(!disk.present_at(&device).unwrap());
    }

    #[test]
    fn accepts_lab_geometry_and_gpt_encoding() {
        let p = fixture();
        p.validate().unwrap();
        let bytes = [
            0x78, 0x56, 0x34, 0x12, 0x11, 0x11, 0x22, 0x22, 0x33, 0x33, 0x44, 0x44, 0x44, 0x44,
            0x44, 0x44,
        ];
        assert_eq!(guid(bytes, true), p.gpt);
    }

    #[test]
    fn rejects_ambiguous_identity_and_rule_injection() {
        let mut p = fixture();
        p.volumes[1].uuid = p.volumes[0].uuid.clone();
        assert!(p.validate().is_err());
        for serial in ["", "USB*", "a\"b", "a\nb"] {
            let mut p = fixture();
            p.serial = serial.into();
            assert!(p.validate().is_err());
        }
    }

    #[test]
    fn four_k_geometry_uses_kernel_units() {
        let mut p = fixture();
        assert_eq!(p.logical_block_size, 512);
        p.logical_block_size = 4096;
        p.validate().unwrap();
        for start in [40, 2049] {
            p.volumes[0].start = start;
            assert!(p.validate().is_err());
        }
        p.volumes[0].start = 2048;
        p.volumes[0].sectors -= 1;
        assert!(p.validate().is_err());
        p.logical_block_size = 1024;
        assert!(p.validate().is_err());
    }

    #[test]
    fn rejects_overlap_overflow_and_missing_root() {
        for start in [0, 2048, 395263, 524288, u64::MAX] {
            let mut p = fixture();
            p.volumes[1].start = start;
            assert!(p.validate().is_err());
        }
        let mut p = fixture();
        p.volumes.remove(0);
        assert!(p.validate().is_err());
    }
}
