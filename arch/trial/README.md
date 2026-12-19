# Optional GRUB entry

**Keep the system drive connected.** A timeout, stopped probe or failed offline check invalidates the rehearsal. Do not install after a failure.

Use an expendable Arch installation with verified backups, rescue media and a working normal boot entry. Keep the drive connected. A fallback boot cannot restore lost writes.

The builder expects a systemd mkinitcpio setup, GRUB sourcing an unused `custom.cfg`, the stock Linux kernel and four direct GPT partitions on one USB disk. Use ext4 for `/`, `/home` and `/boot`, and FAT for `/boot/efi`. The disk must report a simple serial, 512-byte logical sectors and write-through caching. The trial disables fstab, disk swap discovery and hibernation.

## Rehearse

Start from the normal boot entry. Use the [Arch dependencies](../README.md) plus GRUB, dosfstools, mtools and e2fsprogs with tar support.

```sh
./arch/trial/build
./arch/trial/test
```

The VM boots the staged initramfs with synthetic filesystems and a dummy swap partition. Its root includes the device-mapper rules needed to preserve mapper names after switching out of the initramfs. The probe checks that the process pauses, the four mounts retain their identities and writes resume through open files.

`TRIAL_PASSED` ends the guest checks. Wait for the host script to exit successfully. It checks each filesystem offline and compares the saved record on each volume with the expected bytes before writing `tested`.

The builder keeps disk identifiers and rollback files outside the checkout. Preserve this private directory.

```sh
stage=$(cat "${XDG_STATE_HOME:-$HOME/.local/state}/usb-root/last-trial")
```

After a VM failure, `$stage/last-failure.log` contains selected event names from the last failed run. Keep the full `serial.log` private. Run `./arch/test/trial-verification` for focused checks with a simulated guest and temporary filesystems.

## Install and check

Only after a successful rehearsal, inspect the staged files and run `sudo ./arch/trial/install "$stage"`. This adds two files under `/boot`. It leaves the normal entry intact.

Select **Arch Linux (USB Recovery - experimental)** manually. Run `sudo ./arch/trial/check` after login. If boot or verification fails, return to the ordinary entry with the drive attached.

## Rollback

Boot normally. Compare `/boot/grub/custom.cfg` and `/boot/initramfs-linux-usbroot.img` with the staged copies. Remove only matching trial files, menu first. Preserve any edited menu. The trial image does not update automatically. Rebuild and rehearse after kernel, layout or hardware changes.
