# Recovery and testing

The [watcher](../src/bin/replugd/watch.rs) starts in a systemd initramfs. It keeps its tools under `/run` across the switch to the real root.

```text
mounted filesystems
    └─ linear map per partition
        └─ dm-multipath with queue_if_no_path
            └─ replaceable linear map
                └─ USB disk
```

The watcher checks the kernel disk sequence every 150 ms and polls the single multipath path every six ticks during normal operation. These intervals exclude command and scheduling delays. A missing or replaced disk triggers `waiting`. A failed path on a still-visible disk triggers `degraded (path failed)`. If the disk sequence or path status cannot be read, the watcher reports `degraded` and retries the observation.

On confirmed removal or path failure the watcher asks the kernel to freeze `user.slice`. System services may still write. During recovery, `/run/usb-root/freeze-state` distinguishes `requested` from `confirmed` using the kernel's `cgroup.events`. A missing slice reports `unavailable`. Failed requests or observations report `failed` with the reason. Disk discovery continues in all these states, since a task waiting for storage may be unable to freeze.

The watcher reports `thawing` until the kernel reports `frozen 0` after release. It leaves a pre-existing freeze alone and reports `foreign`. The storage state `online` is separate from these observations. Freezer status records the last observation during a transition, so it can change independently of an application's heartbeat.

## Reading status

Run `replugd status` as an ordinary user, or `target/release/replugd status` after a default local build. A normal boot reports `unprotected`. A protected boot publishes only a boot-relative timestamp and a fixed label in `/run/replugd/status`. Device information, errors and approval files stay in the private `/run/usb-root` directory.

| Report | Next step |
| --- | --- |
| healthy | Keep the drive attached. The watcher, maps, writable mounts and swap passed the latest sample. |
| unprotected | Check the boot entry, mount stack and swap. Leave storage attached. |
| waiting | Return only the same unchanged disk. For a manual approval use the independent console described below. |
| rejected | Check for the wrong drive, duplicate identities or changed metadata. Never approve uncertain media. |
| failed | Keep attached media in place. Inspect the service from RAM. A stalled verification or mapper call may never return. |

The supervisor samples worker progress every 450 ms. A sample or worker heartbeat older than five seconds fails the status check. This timer only changes diagnostics. No timeout approves a disk, kills a mapper command or releases queued writes. During online operation the observer checks PID 1's mount table, the mapper chain and sequences, physical partition mounts, reported cache policy and active swap. The private `protection` file holds the last online check result. Changes between samples, other mount namespaces and arbitrary raw writes can escape detection.

While a recovery is pending, a separate RAM thread displays one line on Linux virtual console 1 and clears it on recovery. This is a text console, with no graphical overlay or automatic VT switch. A failed console or reporter cannot approve a disk or block the recovery loop. An ordinary shell may need the missing disk to start the CLI.

## Choosing a reconnect policy

Enroll only a known, trusted disk. Boot establishes the baseline. At reconnect, the [identity checks](../src/bin/replugd/profile.rs) cover USB serial, capacity, sector size, cache policy, GPT ID, partition geometry and filesystem IDs. The watcher repeats them even when the disk sequence is unchanged. It checks that the expected path is active and the disk sequence still matches before releasing a freeze it requested.

The watcher compares the first two logical sectors plus 16 KiB byte for byte with the copy kept in RAM at boot. This includes the protective MBR, the primary GPT header and the usual first 16 KiB of entries. It also checks for conflicting serials before and after reading the disk and before resuming the link. Approval cannot override a failed check.

Neither check detects a stale clone with identical metadata, changed file contents, changes confined to the backup GPT or a lost acknowledged write. Keep the same drive under exclusive control, leave it unmodified while detached and use hardware that honors durable writes. Keep independent backups.

- **Manual approval is the default** for `replugd profile`, `arch/trial/build` and profiles missing `exclusive_custody`. This applies to recovery after a worker restart too. Before testing, prepare a root shell outside `user.slice` with its tools in RAM. An ordinary terminal on the missing root filesystem may be unusable.
- **Automatic reconnect** requires `replugd profile --exclusive-custody` or `./arch/trial/build --exclusive-custody`. These set `"exclusive_custody": true`. The disposable demo and automatic QEMU fixtures opt in. If custody is ever lost, keep the disk disconnected from the waiting system. It could accept a modified disk automatically.

For a manual recovery, inspect the pending device, kernel disk sequence and unique ticket from that independent root shell.

```sh
read -r ticket < /run/usb-root/pending && printf '%s\n' "$ticket"
```

Only if you can independently confirm that this is the original, unchanged disk, approve that exact ticket once.

```sh
printf '%s\n' "$ticket" > /run/usb-root/approve
```

A removal, failed identity check, new worker or reconnect attempt invalidates that ticket. Keep writes queued if you cannot establish what happened to the disk. Do not automate approval for real disks.

## Recovery after a fault

After setup a [supervisor](../src/bin/replugd/watch/supervisor.rs) runs the watcher from RAM. If the watcher exits, the supervisor waits for any surviving mapper command to finish before starting another watcher. The replacement rechecks the disk and the kernel sequence numbers of the original maps. It replaces any pending table, accounts for an already suspended link and verifies the backing device before reinstating the path.

Failed reconnect commands trigger another verification attempt. A failed thaw leaves the watcher waiting and retrying. The [freeze record](../src/bin/replugd/watch/freeze.rs) identifies the cgroup that the watcher froze. If the watcher dies between requesting and recording a freeze, it leaves an uncertain freeze in place for manual inspection.

Recovery can still stall if the supervisor or whole service is killed, a kernel operation hangs or the disk never returns. Detection time depends on the USB stack. Five seconds is a test interval. There is no write replay log or protection against an altered clone.

## Arch x86-64

Use the running kernel's installed image and modules, Rust with Cargo, jq, systemd, mkinitcpio, device-mapper, e2fsprogs, util-linux, diffutils, SQLite and QEMU x86 with SeaBIOS. Run from the repository root without sudo. The scripts prefer local QEMU tools under `.tools/usr` if present.

```sh
./arch/test/run
./arch/test/run --stress
./arch/test/run --outage
./arch/test/run --4kn
./arch/test/run --custody
./arch/test/run --recovery
./arch/test/run --spare
```

The first test builds the package and boots three guests to provision, exercise and inspect a synthetic disk. It fails the path with the disk attached and a duplicate serial present. A direct read must stay blocked until the decoy leaves, then return the original 4 KiB with an unchanged disk sequence. The test also disconnects the virtual USB disk, rejects the decoy and verifies both filesystems offline. Look for `PROBE_PATH_QUEUED`, `PROBE_PATH_RECOVERED` and `FIXTURE_VERIFIED`.

The `--stress` and `--custody` fixtures use the packaged watcher. Each blocks two concurrent writers with fsync and a SQLite WAL commit with full synchronization across three disconnects, including a rapid second removal during USB enumeration. The host compares both files and the SQLite integrity check and rows against acknowledgements captured over the serial console. Both filesystems must pass offline checks.

`--stress` changes a GPT partition label on a clone. `--custody` uses a stale copy from before the session writes, with identical identifiers and partition metadata. The probe withholds approval from that clone and tries a stale ticket on the correct disk before approving it. Both tests check kernel write counters on the decoy and verify its entire image against the original checksum.

The `--outage` variant holds the first disconnect for at least 60 guest seconds with 400 MiB allocated on tmpfs. It records the multipath device's in-flight I/O count, available memory and worker heartbeat every ten seconds. The three writer fixtures print guest timing distributions. See [measurements and limitations](../EVIDENCE.md).

The `--4kn` guest uses a 4096-byte logical and physical sector USB disk. It compares direct-boot enrollment with the expected profile, boots the protected entry, runs the decoy and unplug tests, checks both filesystems offline and boots directly again. Linux reports partition offsets and sizes in 512-byte units even here. The profile stores logical sector size separately and assumes 512 for old profiles.

The `--recovery` fixture injects failures during reload, suspend, resume, path reinstatement and thaw. At each step it disconnects the virtual disk again and kills the worker. It checks that the replacement keeps the freeze until recovery, preserves a separate pre-existing freeze and completes writes on both filesystems. It also denies freeze writes through a read-only cgroup mount and verifies that disk recovery proceeds. The fault injector is confined to the test guest.

The `--spare` fixture exercises the spare probe with correct and incorrect media. All fixtures use disposable virtual disks.

## Rust tests

The full suite also needs cpio, kmod, SQLite and QEMU's blklogwrites driver. The guest contains a formatter. Never install it on a host.

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --locked --bins
cargo test --locked -- --include-ignored --test-threads=2
```

Run one experiment with `target/debug/replugd-lab root`. Other modes are `control`, `multipath`, `writable`, `stress`, `crash` and `power`. The [scenarios](../scenarios/) cover repeated faults, checksummed records and SQLite. The power test compares three overwritten blocks with two serially witnessed syncs, drops a flush and tries 21 partial sector-prefix overwrites. See [the durability boundary](../EVIDENCE.md#durability-boundary).

## Layout coverage

| Configuration | Scope |
| --- | --- |
| Arch systemd mkinitcpio, USB GPT, 512-byte logical sectors | Packaged ext4 root and home fixtures, optional four-volume GRUB rehearsal and disposable UEFI image |
| Arch GPT 4Kn | Experimental ext4 root and home only, tested in QEMU. The GRUB trial, UEFI image and spare probe still require 512-byte sectors. |
| LUKS | Unsupported. Needs an unlock path and recovery tests across the encryption layer. |
| LVM | Unsupported. Needs volume activation, identity and rollback tests. |
| Btrfs | Unsupported. Needs subvolume enrollment and offline integrity checks. |
| Other distributions or initramfs systems | Unsupported. Require their own boot hooks and end-to-end rehearsal. |

Each additional layout needs enrollment, boot, unplug, decoy rejection, offline integrity checks and a return to normal boot before inclusion.

## Packaging

`./arch/build` packages the `replugd` watcher, service and mkinitcpio hook. Verify with `(cd dist && sha256sum -c SHA256SUMS)`.

The builder uses jq to read the executable path from Cargo. Run `./arch/test/packaging` to compare the packaged binary with clean and incremental builds in both default and custom target directories.

Keep `target/`, `dist/`, `.tools/`, profiles, generated rules, boot images and logs out of source releases. They can contain local paths or device identifiers. The [test profile](test/profile.json) uses invented values.
