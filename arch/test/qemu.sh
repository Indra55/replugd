# shellcheck shell=bash
# Source from the repository root before switching to the temporary VM directory.
qemu=(/usr/bin/qemu-system-x86_64)
if [[ -x .tools/usr/bin/qemu-system-x86_64 ]]; then
    qemu=(env LD_LIBRARY_PATH="$PWD/.tools/usr/lib" "$PWD/.tools/usr/bin/qemu-system-x86_64" -L "$PWD/.tools/usr/share/qemu")
fi
qemu+=(
    -nodefaults -no-user-config -no-reboot -display none -nic none
    -machine 'q35,accel=tcg' -cpu max -smp 2 -monitor stdio -device 'qemu-xhci,id=xhci'
    -blockdev 'driver=raw,node-name=media,file.driver=file,file.filename=disk.raw'
)

# stdout goes to the QEMU monitor. Keep private guest logs out of diagnostics.
wait_for() {
    local log=$1 marker=$2 i
    for ((i=0; i<${4:-600}; i++)); do
        if grep -qsF "$marker" "$log"; then return; fi
        if [[ -n ${3:-} ]] && grep -qsE "$3" "$log"; then break; fi
        sleep 0.1
    done
    echo "Guest stopped or timed out waiting for $marker" >&2
    echo quit
    exit 1
}
