# Recovery evidence

These experiments cover a running, powered host and a returning USB disk. Keep the system drive connected. Run the [Arch fixtures](arch/README.md#arch-x86-64) as an ordinary user. They use disposable virtual disks without physical disk passthrough.

## What was tested

The December 2026 development runs used Arch x86-64, Linux 7.2.9-arch1-1, QEMU 11.1.3 with TCG, mkinitcpio 42.2 and Rust 1.99.0.

| Experiment | Reproduce | Observation and limits |
| --- | --- | --- |
| Packaged watcher | `./arch/test/run --stress` and `--custody` | Two fsync writers and a SQLite WAL commit resumed in each of three rounds per mode. The decoy received zero observed writes and its checksum matched. Files and database rows matched the serial acknowledgements offline. SQLite integrity and both ext4 checks passed. |
| Protection changes | Same two fixtures | The public report changed on unmount, overmount and disk swap. An unprivileged process could read status. The text console showed a rejected disk while the session was frozen and cleared after recovery. |
| Interrupted recovery | `./arch/test/run --recovery` | A held mapper operation reported a stall. Retrying after failures, removal and worker termination passed through reload, suspend, resume, reinstatement and thaw. A foreign freeze remained in place. An indefinitely stuck kernel call can still prevent recovery. |
| Native 4 KiB sectors | `./arch/test/run --4kn` | Enrollment matched the two-volume profile, a duplicate serial and wrong disk were rejected, both ext4 checks passed and normal direct boot read back the records. |
| Synthetic four-volume rehearsal | `./arch/test/trial-verification --qemu` | Booted an invented layout, paused the session and recovered all four records. Three ext4 checks and one FAT check passed offline. No real boot entry was installed. |
| Trial and upgrade | `./arch/test/trial-verification` and `./arch/test/upgrade` | Simulated guest failures invalidated the previous marker. The temporary boot tree rejected a stale kernel and edited entry. Rollback preserved unrelated entries and the normal boot files. These fixtures cannot authorize installation. |
| [Read-only spare probe](arch/SPARE.md) | `./arch/test/run --spare` rehearses the probe in QEMU | Checks a queued 4 KiB read and matching bytes. This provides no evidence about mounted filesystems or writes. |
| [Writable UEFI demo](arch/image/README.md) | Disposable USB flash drive | The operator reported 20/20 reconnects and 40 verified files in one boot. This covers the stick and its test workload. The SSD uses a different controller. |
| [SSD layout rehearsal](arch/trial/README.md) | `./arch/trial/build` then `./arch/trial/test` | The default manual policy passed a virtual disconnect with the installed kernel and the four enrolled USB SSD partition offsets and sizes. All four offline filesystem and record checks passed. QEMU used synthetic data and approved its own returning disk. No physical disk was passed through. |
| Automatic recovery rehearsal | `./arch/trial/build --auto-from` with the earlier SSD stage, then `./arch/trial/test` | The synthetic four-volume guest recovered with no approval helper. The desktop heartbeat paused and resumed. All four offline checks and file comparisons passed. |
| Automatic boot selection | `./arch/test/automatic-grub` and `./arch/test/automatic` | In QEMU with OVMF, GRUB selected automatic recovery only for the enabled, matching image. The trial, one-shot boot, changed kernel and damaged image retained the ordinary selection. Temporary installation tests simulated the physical result, verified refusal after failure and restored the original menu on removal. |
| Physical USB SSD, connected boot | December 21, 2026, separate GRUB entry with manual approval | The operator's privileged boot check passed on all four mounts. Live checks showed a healthy watcher with an advancing heartbeat, zero systemd restarts and zram-only swap. On each of root and home, an 8 MiB synced file matched the source checksum on direct readback. Each temporary SQLite database passed integrity and row checks after 32 WAL commits with full synchronization. The SSD stayed attached throughout. |
| [Physical USB SSD, one disconnect](arch/trial/README.md#supervised-physical-console) | December 21, 2026, manual approval via the temporary RAM console | The operator reported a pass. The drive returned under a new device name and disk sequence. Both open files matched by direct readback. All four mounts remained writable at post-check, the desktop thawed, and the watcher was healthy with zero systemd restarts. No test writes were deliberately queued on the physical SSD. |
| [Physical USB SSD, automatic recovery](arch/trial/README.md#automatic-recovery-on-the-usb-ssd) | December 21, 2026, one disconnect without manual approval | The operator reported both open files matched by direct readback and the conditional GRUB default was enabled. Live checks confirmed all four writable mounts, a thawed desktop slice, a healthy watcher with zero systemd restarts and zero errors on all three ext4 counters. No active-write durability test was performed. |
| Historical physical SSD trial | Archived observation only, exact build unknown | One recorded recovery in 6.63 s, same daemon, three matching samples and four writable mounts. No whole-disk comparison or independent durability check. This cannot validate the current build or another drive. |

In the automatic SSD trial, kernel source timestamps put USB disconnect at 188.518 s, SCSI attachment at 194.820 s and multipath reinstatement at 194.962 s after boot. That is 6.44 s from removal to path restoration, including time unplugged, and 143 ms from attachment to restoration. These timings exclude desktop thaw. The kernel log showed no filesystem or I/O errors during the trial. The next unattended GRUB selection remains unverified.

In the manual SSD trial, kernel source timestamps put USB disconnect at 331.372 s, SCSI disk attachment at 339.887 s and multipath reinstatement at 346.112 s after boot. The 14.74 s interval includes device discovery and manual approval. The 23.701 s service runtime also includes setup and operator interaction. The three ext4 error counters were zero afterward, and the kernel log showed no filesystem or I/O errors during the trial. These observations cover a single recovery and two file samples. The temporary approval console exited after the run. An unexpected disconnect on this manual boot still requires an independent way to approve the returning disk.

During development, probing a partition attribute below ordinary sysfs files caused a false unprotected report. The observer now visits directories only. Both writer fixtures subsequently passed. A failed or timed-out run counts as inconclusive until the corresponding offline checks succeed.

## Timing and queue pressure

Each column below is one independent boot with three disconnections. Values are minimum / median / maximum in guest milliseconds from `/proc/uptime`, with 10 ms resolution. A zero can mean two events in one tick. These small samples include scheduling delays and emulation overhead.

| Phase | Automated stress | Manual approval fixture |
| --- | ---: | ---: |
| Guest drop request to watcher detection | 350 / 370 / 1280 | 110 / 220 / 370 |
| Detection to observed freeze | 10 / 20 / 30 | 0 / 10 / 10 |
| Freeze to matching candidate seen | 2140 / 2950 / 4880 | 1930 / 3140 / 4730 |
| Candidate to first verified identity | 10 / 30 / 40 | 30 / 40 / 40 |
| Verification to permission | 0 / 10 / 10 | 710 / 720 / 930 |
| Permission to mapper command completion | 170 / 440 / 660 | 170 / 290 / 480 |
| Candidate seen to first observed direct read completion | 290 / 510 / 720 | 930 / 1260 / 1300 |

The first interval includes host monitor delivery. Waiting includes the injected delay, decoys, USB enumeration and polling. The manual fixture deliberately tries a stale ticket before granting permission. The last row overlaps verification and restoration. The queued read can finish before the mapper command returns to userspace. These numbers do not predict hardware latency.

Run `./arch/test/run --outage` to hold the disk out for at least a minute with 400 MiB of tmpfs data in a 768 MiB VM. Six samples ten seconds apart tracked 20–21 in-flight requests at the multipath device, 94,532 KiB available memory and an advancing worker heartbeat. During the long disconnect, the watcher waited 66.10 s from freeze confirmation to candidate discovery. The direct read finished 310 ms after discovery. All three writers remained blocked during sampling. The test passed offline file, SQLite and filesystem checks. In-flight requests measure outstanding work at that layer. The experiment establishes no maximum outage or memory bound.

## Durability boundary

Run `cargo build --locked --bins` and `target/debug/replugd-lab power`. A guest overwrites three 4 KiB blocks three times. For each of the first two generations, the host requires a serial acknowledgement with a matching payload checksum after sync. It keeps those expected bytes independently of QEMU's write trace. Replay checks the acknowledged generations at the next write boundary. A second guest reads the reconstructed last synced generation.

Dropping the second flush exposed the older generation. Persisting a prefix of one through seven 512-byte sectors in each final overwrite produced 21 torn-block cases. This is a bounded model. Other orderings, controller caches and SSD firmware can behave differently.

Replugd has no persistent replay log. Host reset discards queued writes. A lost flush, torn overwrite or altered clone can destroy even previously acknowledged data. Recovery from those failures needs an independent durable copy. A future write log would need independent persistent storage, ordering across flushes, a defined acknowledgement point, identity checks and crash-safe replay before it could change this guarantee.
