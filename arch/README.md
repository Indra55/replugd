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

On confirmed removal or path failure the watcher requests a freeze of `user.slice`. System services may still write. The [identity checks](../src/bin/replugd/profile.rs) cover USB serial, capacity, sector size, cache policy, GPT ID, partition geometry and filesystem IDs. The watcher repeats them even when the disk sequence is unchanged. It checks that the expected path is active and the disk sequence still matches before releasing a freeze it requested.

After setup a [supervisor](../src/bin/replugd/watch/supervisor.rs) runs the watcher from RAM. If the watcher exits, the supervisor waits for any surviving mapper command to finish before starting another watcher. The replacement rechecks the disk and the kernel sequence numbers of the original maps. It replaces any pending table, accounts for an already suspended link and verifies the backing device before reinstating the path.

Failed reconnect commands trigger another verification attempt. A failed thaw leaves the watcher waiting and retrying. The [freeze record](../src/bin/replugd/watch/freeze.rs) identifies the cgroup that the watcher froze. If the watcher dies between requesting and recording a freeze, it leaves an uncertain freeze in place for manual inspection.

Recovery can still stall if the supervisor or whole service is killed, a kernel operation hangs or the disk never returns. Detection time depends on the USB stack. Five seconds is a test interval. There is no write replay log or protection against an altered clone.

## Arch x86-64

Use the running kernel's installed image and modules, Rust with Cargo, jq, systemd, mkinitcpio, device-mapper, e2fsprogs, util-linux, diffutils and QEMU x86 with SeaBIOS. Run from the repository root without sudo. The scripts prefer local QEMU tools under `.tools/usr` if present.

```sh
./arch/test/run
./arch/test/run --recovery
./arch/test/run --spare
```

The first test builds the package and boots three guests to provision, exercise and inspect a synthetic disk. It fails the path with the disk attached and a duplicate serial present. A direct read must stay blocked until the decoy leaves, then return the original 4 KiB with an unchanged disk sequence. The test also disconnects the virtual USB disk, rejects the decoy and verifies both filesystems offline. Look for `PROBE_PATH_QUEUED`, `PROBE_PATH_RECOVERED` and `FIXTURE_VERIFIED`.

The `--recovery` fixture injects failures during reload, suspend, resume, path reinstatement and thaw. At each step it disconnects the virtual disk again and kills the worker. It checks that the replacement keeps the freeze until recovery, preserves a separate pre-existing freeze and completes writes on both filesystems. The fault injector is confined to the test guest.

The `--spare` fixture exercises the spare probe with correct and incorrect media. All three fixtures use disposable virtual disks.

## Rust tests

The full suite also needs cpio, kmod, SQLite and QEMU's blklogwrites driver. The guest contains a formatter. Never install it on a host.

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --locked --bins
cargo test --locked -- --include-ignored --test-threads=2
```

Run one experiment with `target/debug/replugd-lab root`. Other modes are `control`, `multipath`, `writable`, `stress`, `crash` and `power`. The [scenarios](../scenarios/) cover repeated faults, checksummed records and SQLite. The power test models one volatile block. It cannot predict SSD firmware behavior.

## Packaging

`./arch/build` packages the `replugd` watcher, service and mkinitcpio hook. Verify with `(cd dist && sha256sum -c SHA256SUMS)`.

The builder uses jq to read the executable path from Cargo. Run `./arch/test/packaging` to compare the packaged binary with clean and incremental builds in both default and custom target directories.

Keep `target/`, `dist/`, `.tools/`, profiles, generated rules, boot images and logs out of source releases. They can contain local paths or device identifiers. The [test profile](test/profile.json) uses invented values.
