# Optional GRUB entry

**Keep the system drive connected.** A timeout, stopped probe or failed offline check invalidates the rehearsal. Do not install after a failure.

Use an expendable Arch installation with verified backups, rescue media and a working normal boot entry. Keep the drive connected. A fallback boot cannot restore lost writes.

The builder expects a systemd mkinitcpio setup, GRUB sourcing `custom.cfg`, the stock Linux kernel and four direct GPT partitions on one USB disk. Use ext4 for `/`, `/home` and `/boot`, and FAT for `/boot/efi`. The disk must report a simple serial, 512-byte logical sectors and write-through caching. The trial disables fstab, disk swap discovery and hibernation.

## Rehearse

Start from the normal boot entry. Use the [Arch dependencies](../README.md) plus GRUB, dosfstools, mtools and e2fsprogs with tar support.

```sh
./arch/trial/build
./arch/trial/test
```

By default, reconnect needs [manual approval from an independent root shell](../README.md#choosing-a-reconnect-policy). The synthetic QEMU probe approves its own known disk. For automatic reconnect, use `./arch/trial/build --exclusive-custody` only if you retain exclusive control of the unchanged drive throughout the session. Rebuild and rehearse when changing policy.

The build records SHA-256 checksums for `custom.cfg`, `initramfs-linux-usbroot.img`, `args`, `stage/etc/usb-root.json`, `/boot/vmlinuz-linux` and `/etc/fstab`. The rehearsal checks all six files before and after the VM runs. Rebuild and rehearse if any file changes or the trial uses an older manifest. Use only a trusted staging directory. The checksums detect stale files and provide no authentication.

QEMU boots `/boot/vmlinuz-linux` with the staged initramfs and the GRUB kernel arguments. It appends only these options for serial diagnostics, panic handling and the probe.

```text
console=ttyS0 panic=1 systemd.log_target=console systemd.log_color=no systemd.unit=probe.service
```

The VM uses synthetic filesystems and a dummy swap partition. Its root includes the device-mapper rules needed to preserve mapper names after switching out of the initramfs. The probe checks that the process pauses, the four mounts retain their identities and writes resume through open files.

`TRIAL_PASSED` ends the guest checks. Wait for the host script to exit successfully. It checks each filesystem offline and compares the saved record on each volume with the expected bytes before writing `tested`.

The builder keeps disk identifiers and rollback files outside the checkout. Preserve this private directory.

```sh
stage=$(cat "${XDG_STATE_HOME:-$HOME/.local/state}/usb-root/last-trial")
```

After a VM failure, `$stage/last-failure.log` contains selected event names from the last failed run. Keep the full `serial.log` private. Run `./arch/test/trial-verification` for focused checks with a simulated guest and temporary filesystems. Add `--qemu` for a real four-volume boot on invented disk IDs and the running kernel. That fixture discards its own temporary stage and cannot authorize a host installation.

## Check the attached disk

From the normal boot, keep the drive connected and run the read-only preflight from the trusted checkout used for the rehearsal.

```sh
sudo ./arch/trial/preflight "$stage"
```

For an older unmarked installation, pass its original staging directory as a second argument. Preserve that directory before building a new trial. The check requires the entire installed custom menu and trial image to match the earlier rehearsal. A managed installation is checked with `manage status` instead.

The preflight compares the new rehearsal to the four mounted partitions, then uses the watcher's USB identity, GPT and filesystem checks on the attached disk. It checks the ordinary GRUB references and syntax. Disk swap can be active on this ordinary boot. A pass neither enables recovery nor tests a real disconnect. Keep the drive attached.

## Install and check

Only after a successful rehearsal, inspect the staged files and run `sudo ./arch/trial/install "$stage"`. The installer verifies the tested manifest and checks that all four mount points still use the enrolled filesystem UUIDs, types and partition numbers, offsets and sizes on one disk. It installs the image and appends a marked menu entry to `/boot/grub/custom.cfg`, creating that file if needed. It refuses a pre-existing trial image, ambiguous trial references and linked custom menus. Keep other boot-file editors and package upgrades stopped during installation or rollback.

Select **Arch Linux (USB Recovery - experimental)** manually. Run `sudo ./arch/trial/check` after login. If boot or verification fails, return to the ordinary entry with the drive attached.

### Keep an existing unmarked recovery entry

Save the path to the original rehearsal as `legacy` before building. If the original entry is still the last build, use the following sequence from the ordinary boot. Keep the drive attached throughout.

```sh
state=${XDG_STATE_HOME:-$HOME/.local/state}/usb-root
legacy=$(cat "$state/last-trial")
./arch/trial/build --alongside && ./arch/trial/test
```

Only after a successful rehearsal, review the new stage and install with both paths.

```sh
stage=$(cat "$state/last-trial")
sudo ./arch/trial/install "$stage" "$legacy"
```

This repeats the read-only preflight. The original menu must consist of exactly the expected unmarked entry, and the installed image must match its original rehearsal. The installer adds **Arch Linux (replugd SSD trial)** with a separate `/boot/initramfs-linux-replugd.img`. It leaves the old image and boot default alone. A missing or changed original rehearsal, kernel or fstab stops installation.

After `INSTALLED`, select the new entry manually and run `sudo ./arch/trial/check`. This is a connected boot test. Leave the drive attached even after a pass. The default policy requires independent manual approval for reconnection. Return to the normal entry before rollback. The rollback command removes only the managed block and its corresponding image.

## Supervised physical console

The one-cycle launcher uses a desktop on tty1, an unused tty9 and manual approval. A physical disconnect can hang the machine or corrupt data. Verify a separate backup and recovery access first. Keep the original drive under exclusive control.

Both physical tests require an ignored file named `arch/trial/physical.local.json`. Use the exact model printed by `lsblk -dn -o MODEL` for the enrolled USB disk, its size in 512-byte units from `/sys/block/<disk>/size`, and the AC adapter name under `/sys/class/power_supply`. The launcher checks these values against the active mapper path and the adapter's online status. The following example uses invented values.

```json
{"model":"Example USB SSD","sectors":1048576,"power_supply":"AC"}
```

Build as an ordinary user in a trusted checkout. The QEMU test boots synthetic filesystems, sends keyboard input to a virtual console and checks rejection of an incorrect code before recovery. It uses a guest service file in place of the host's transient service launcher.

```sh
rustc --edition=2024 -O -C target-feature=+crt-static -C strip=symbols "$PWD/arch/trial/console.rs" -o target/replugd-console
./arch/test/trial-verification --console
```

Save and close work, connect the charger and keep the lid open. From the desktop run `sudo ./arch/trial/physical`. This starts a dedicated system service outside the desktop slice. Its statically linked console runs from tmpfs. The launcher keeps two files open for direct readback, syncs storage and inhibits ordinary idle and sleep requests.

1. The launcher switches to a dedicated text screen. Check for the REPLUGD banner. Enter alone cancels before arming. Type `ready` and press Enter to arm.
2. Only at `UNPLUG`, disconnect the SSD once. Reconnect the same unchanged drive to the same port after two seconds, even if the display stops updating.
3. Only if certain of the returning drive, type the displayed four characters and press Enter. They confirm the current ticket. They cannot authenticate the disk. A changed ticket requires a fresh decision.
4. The launcher returns to the desktop after recovery or cancellation. If the switch fails after `RECOVERED`, use Ctrl+Alt+F1. Wait for the boot checks and both direct file comparisons to pass. On failure, keep the drive attached. Do not repeat the disconnect.

The launcher does not intentionally issue writes during removal. Background services can still write. A pass covers this freeze, return, thaw and two file samples. It cannot establish write durability.

## Automatic recovery on the USB SSD

Configure the local physical test settings above. Use only with a verified independent backup and exclusive control of the unchanged SSD. Matching metadata cannot distinguish an altered clone. Keep the drive connected except at the single supervised prompt. This workflow uses the existing Arch GRUB custom menu and a separate image under `/boot/replugd-auto`. It leaves the ordinary boot files and manual trial entries in place.

1. Set `previous` to a trusted, previously rehearsed direct enrollment for this disk. As an ordinary user, run the following commands from the checkout. The automatic guest must resume without writing an approval ticket.

   ```sh
   export XDG_STATE_HOME="$PWD/target/automatic"
   ./arch/trial/build --auto-from "$previous" && ./arch/trial/test
   ```

2. Boot ordinary Arch. Run `sudo ./arch/trial/auto install` to compare the attached disk against the rehearsal and add **Arch Linux (replugd automatic)**. Leave the existing default in place until the physical test.
3. After `INSTALLED`, reboot and select **Arch Linux (replugd automatic)**. Save work, connect AC power and run `sudo ./arch/trial/auto finish`. Only at `UNPLUG`, disconnect the SSD once. Reconnect it to the same port after two seconds even if the desktop is frozen. No approval code is used. Wait for both `PASS` and `ENABLED`. If the test fails, keep the drive connected and use ordinary Arch. The launcher checks two open files and the recovery events, and cannot prove write durability.
4. Verify the next default boot with `sudo ./arch/trial/check`. Use `sudo ./arch/trial/auto disable` to restore the ordinary default. From ordinary Arch, `sudo ./arch/trial/auto remove` removes the matching automatic entry and files.

GRUB checks the kernel and automatic image against their recorded hashes before offering the automatic entry or changing the default. A kernel change leaves the previous ordinary default in effect. Run `sudo ./arch/trial/auto status` to check for staleness. After a kernel update, boot ordinary Arch, remove the stale automatic entry and make a fresh direct rehearsal with `./arch/trial/build && ./arch/trial/test`. Use the resulting stage as `previous` above. The guard detects changes, provides no authentication, and cannot recover a kernel that hangs after selection.

Use `./arch/test/automatic` for a temporary installation with simulated physical results and `./arch/test/automatic-grub` for a GRUB selection test under QEMU and OVMF.

## Manual trial upgrades and rollback

Run `sudo ./arch/trial/manage status` after a kernel update and before selecting the trial. It compares the installed kernel, managed menu body and image against the fingerprints recorded during installation. The check is manual. GRUB can still select a stale trial. Always choose normal boot when a check fails.

1. Boot the normal entry with the drive connected. After an upgrade, ensure the running kernel matches the new installed image.
2. Run `./arch/trial/build` and `./arch/trial/test` again. Use the desired custody option and refresh the `stage` variable. A new build can coexist with an installed trial.
3. Run `sudo ./arch/trial/manage rollback` to remove the previous marked block followed by its matching image. This step also works independently to uninstall a trial. Edited trial files are refused. Unrelated menu entries are preserved.
4. Only after the fresh rehearsal succeeds, install the new stage as above. Verify `manage status` again.

For an older installation without markers, preserve the original staging directory. The separate entry above can coexist with a matching older installation. Leave ambiguous or edited files alone.

Run `./arch/test/upgrade` for an isolated installer, kernel change and rollback simulation. It uses temporary files and simulated mounts. No boot files on the host are modified.
