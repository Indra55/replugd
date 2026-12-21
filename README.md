# replugd

An experimental Linux daemon that keeps an Arch session alive when its external system drive disconnects. The OS stays on the drive.

Linux device-mapper queues disk I/O while the drive is missing. A small Rust service runs from RAM, asks the kernel to pause user sessions and checks the returning disk before reconnecting it. Applications keep their open files.

**Recovery can wait indefinitely.** The watcher defaults to [manual approval](arch/README.md#choosing-a-reconnect-policy) after a disconnect. Automatic reconnect requires explicit enrollment and exclusive control of the drive. A matching disk ID cannot prove the contents are unchanged. A drive that loses acknowledged writes can still corrupt data. Keep independent backups.

On any boot, `replugd status` prints a short protection summary and a safe next step. A healthy report covers current software checks only. See [test results and limits](EVIDENCE.md) for the outage measurements, power-loss model and hardware evidence.

## Try it in QEMU

On Arch x86-64, run as a regular user with Rust, QEMU, mkinitcpio and the [test dependencies](arch/README.md) installed.

```sh
./arch/test/run
```

Keep your drives connected. The test disconnects a virtual disk, rejects a decoy, resumes writes and checks both filesystems offline. Look for `FIXTURE_VERIFIED`.

- [How it works and what the tests cover](arch/README.md)
- [Read-only spare drive test](arch/SPARE.md) · [Disposable boot image](arch/image/README.md)
- [Experimental GRUB entry and rollback](arch/trial/README.md)
