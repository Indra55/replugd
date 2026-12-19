# Recovery and testing

The [watcher](../src/bin/replugd/watch.rs) starts in a systemd initramfs. It keeps its tools under `/run` across the switch to the real root.

```text
mounted filesystems
    └─ linear map per partition
        └─ dm-multipath with queue_if_no_path
            └─ replaceable linear map
                └─ USB disk
```

When the disk disappears, the watcher requests a freeze of `user.slice`. System services may still write. The [identity checks](../src/bin/replugd/profile.rs) cover USB serial, capacity, sector size, cache policy, GPT ID, partition geometry and filesystem IDs. The watcher rechecks the kernel disk sequence before switching paths. It releases only a freeze it requested.

A mismatch leaves I/O queued. A failed map operation can stop recovery. Detection time depends on the USB stack. Five seconds is a test interval. There is no write replay log or protection against an altered clone.

## Arch x86-64

Use the running kernel's installed image and modules, Rust with Cargo, jq, systemd, mkinitcpio, device-mapper, e2fsprogs, util-linux, diffutils and QEMU x86 with SeaBIOS. Run from the repository root without sudo. The scripts prefer local QEMU tools under `.tools/usr` if present.

```sh
./arch/test/run
./arch/test/run --spare
```

The first test builds the package and boots three guests to provision, disconnect and inspect a synthetic disk. The second exercises the spare probe with correct and incorrect media. Neither passes through physical disks.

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
