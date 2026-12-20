# Disposable boot image

The 384 MiB UEFI image runs **20 reconnect cycles in one boot**. After boot, all you do is unplug and reconnect the disposable stick when prompted. The countdowns alone take 8 minutes 30 seconds. Allow extra time for USB detection and verification.

| Cycles | Time to leave the stick out after the freeze |
| --- | ---: |
| 1–5 | 2 seconds each |
| 6–10 | 10 seconds each |
| 11–15 | 30 seconds each |
| 16–20 | 60 seconds each |

## Build and verify in QEMU

Use the [Arch test dependencies](../README.md) plus binutils, dosfstools, mtools, e2fsprogs with tar support, the systemd UEFI stub and edk2-ovmf. Run as a regular user. Each build replaces the local image and checksum.

```sh
./arch/image/build
(cd dist && sha256sum -c usb-root-test.img.sha256)
./arch/image/test
./arch/image/test --large
./arch/image/test --reject-cache
```

The first two tests each drive all 20 cycles on disposable copies of the image at the original size and 16 GiB. The first also reconnects early once and checks that the counter stays on cycle 1. Both check FAT and ext4 offline and compare all 40 files against the 20 distinct checksums captured over serial. The last test verifies refusal of a write-back cache.

## Boot a spare stick

**Flashing erases the destination.** Back up the spare, verify its model, serial and capacity, and exclude mounted, system and swap disks. The builder produces `dist/usb-root-test.img` without flashing hardware. Verify the written image before booting.

1. Shut down completely, then disconnect your normal external system drive. Select the test stick from the one-time x86-64 UEFI menu with Secure Boot off.
2. Wait for **USB ROOT TEST** and **[1/20] UNPLUG**. Unplug only the test stick.
3. During **WAIT**, leave the stick out. At **PLUG IN**, reconnect the same stick to the same port. Keep the stick under exclusive control.
4. Leave it connected through **CHECKING** and **OK**. Wait for the next **UNPLUG**. An early return during the countdown repeats the cycle automatically.
5. After **PASS 20/20**, leave the stick in until automatic power-off. Only then change drives.

If the prompt never appears or you see **STOP**, leave connected drives in place until power-off. Do not remove a drive to troubleshoot a stalled check.

Each cycle opens two files on the stick, one on root and one on home. A RAM-based prompt loop observes the frozen session, queues fresh 4 KiB writes and counts down independently of storage. It requires the heartbeat to resume, the watcher to report healthy and both direct reads to match before advancing. A physical pass covers these records on this stick. It cannot establish power-loss durability or the behavior of a different SSD.
