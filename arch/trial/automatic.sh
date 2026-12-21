# shellcheck shell=bash
# This block is sourced from GRUB's custom.cfg. Leave the previous selection
# untouched on any lookup or checksum failure, and respect one-shot boots.
automatic_block() {
    local boot_id=$1 entry=$2
    [[ $boot_id =~ ^[[:xdigit:]-]+$ ]] || return 1
    cat <<GRUB
# BEGIN replugd-auto
if search --no-floppy --fs-uuid --set=rpboot $boot_id; then
    insmod gcry_sha256
    insmod hashsum
    if [ -s (\$rpboot)/replugd-auto/SHA256SUMS ]; then
        if hashsum -h sha256 -c (\$rpboot)/replugd-auto/SHA256SUMS -p (\$rpboot); then
GRUB
    cat "$entry" || return 1
    cat <<'GRUB'
            if [ -f ($rpboot)/replugd-auto/default ]; then
                if [ -z "$boot_once" ]; then
                    set default=replugd-auto
                fi
            fi
        fi
    fi
fi
# END replugd-auto
GRUB
}
