# Disposable boot image

The 384 MiB UEFI image boots a minimal systemd session with separate ext4 root and home filesystems. It writes test records to the boot stick.

## Build and verify in QEMU

Use the [Arch test dependencies](../README.md) plus binutils, dosfstools, mtools, e2fsprogs with tar support, the systemd UEFI stub and edk2-ovmf. Run as a regular user. Each build replaces the local image and checksum.

```sh
./arch/image/build
(cd dist && sha256sum -c usb-root-test.img.sha256)
./arch/image/test
./arch/image/test --large
./arch/image/test --reject-cache
```

These tests boot disposable copies at the original size and 16 GiB, check both filesystems offline and verify refusal of a write-back cache.

## Boot a spare stick

**Flashing erases the destination.** Back up the spare, verify its model, serial and capacity, and exclude mounted, system and swap disks. The builder produces `dist/usb-root-test.img` without flashing hardware. Verify the written image before booting.

1. Power off and isolate your normal external system drive. Select the spare from the one-time x86-64 UEFI menu with Secure Boot off.
2. Wait for **USB ROOT TEST** and **1/2**. Unplug only the test stick.
3. At **2/2**, reconnect it to the same port. Wait for **PASS** and automatic power-off before changing drives.

If the prompt never appears or you see **STOP**, leave connected drives in place until power-off. **PASS** covers session progress and readback of two records on this stick.
