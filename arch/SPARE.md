# Read-only spare drive test

**Keep the system drive connected.** Use an unused USB drive with a serial number, 512-byte logical sectors and at least 8 MiB capacity. Disable automount and start with the spare disconnected.

Rehearse first with `./arch/test/run --spare`. For the physical test, run `sudo ./arch/spare` from the repository root. It needs permission to load modules and create temporary read-only device maps.

1. At **1/3**, connect only the spare. Leave it unmounted.
2. At **2/3**, confirm the model and size. Unplug only that spare. If unsure, press Ctrl+C.
3. At **3/3**, reconnect it to the same port. Leave it connected until the test exits.

Each prompt allows two minutes. On failure, leave the system drive attached and avoid forcing map removal.

**PASS** means a queued 4 KiB read resumed with matching bytes. The probe checks the returning port, device identifiers, size and a sample of disk contents. It does not test writes or a mounted root.
