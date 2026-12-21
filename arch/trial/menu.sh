# shellcheck shell=bash
# A managed block lives alongside existing menu entries. Hashes guard against
# stale or edited files. They are not an authentication mechanism.
cfg=/boot/grub/custom.cfg
original_img=/boot/initramfs-linux-usbroot.img
alongside_img=/boot/initramfs-linux-replugd.img
img=$original_img
kernel=/boot/vmlinuz-linux
digest() { sha256sum < "$1" | cut -d' ' -f1; }

check_normal_menu() {
    local root_id
    root_id=$(jq -er '.volumes[] | select(.name=="root") | .uuid' stage/etc/usb-root.json)
    [[ -s /boot/initramfs-linux.img && -f /boot/grub/grub.cfg && ! -L /boot/grub ]] || fail "Normal boot files missing."
    grep -Eq '^[[:space:]]*source .*custom[.]cfg' /boot/grub/grub.cfg || fail "GRUB does not include custom.cfg."
    grep -Eq '^[[:space:]]*initrd[[:space:]].*initramfs-linux[.]img' /boot/grub/grub.cfg || fail "Normal initramfs missing from menu."
    grep -Fq "root=UUID=$root_id" /boot/grub/grub.cfg || fail "Normal root missing from menu."
    grub-script-check /boot/grub/grub.cfg
    grub-script-check custom.cfg
}

menu_base() {
    [[ ! -L /boot/grub && ! -L $cfg && ! -L $original_img && ! -L $alongside_img ]] || fail "Unexpected symlink."
    [[ ! -e $cfg || -f $cfg ]] || fail "Unexpected menu type or hard link."
}

inspect_menu() {
    menu_base
    [[ -f $cfg ]] || fail "Managed menu missing."
    [[ $(grep -c '^# replugd-' "$cfg") == 2 ]] || fail "Missing or duplicate markers."
    local marker body image_hash
    marker=$(grep -n '^# replugd-begin ' "$cfg")
    first=${marker%%:*}
    read -r _ _ prior separator kernel_hash image_hash body <<<"${marker#*:}"
    last=$(grep -n '^# replugd-end$' "$cfg" | cut -d: -f1)
    [[ $kernel_hash =~ ^[a-f0-9]{64}$ ]] || fail "Invalid kernel fingerprint."
    [[ $prior == absent || $prior == present ]] || fail "Invalid marker."
    [[ $separator == 0 || $separator == 1 ]] || fail "Invalid menu separator."
    (( first > separator && last > first+1 )) || fail "Invalid marker range."
    local range="$((first+1)),$((last-1))p"
    [[ $(sed -n "$range" "$cfg" | sha256sum | cut -d' ' -f1) == "$body" ]] || fail "Edited trial menu."
    # Derive the rollback target only from the verified block, never from
    # other entries or the presence of an image in /boot.
    case $(sed -n "$range" "$cfg" | grep -E '^[[:space:]]*initrd ') in
        "    initrd /initramfs-linux-usbroot.img") img=$original_img ;;
        "    initrd /initramfs-linux-replugd.img") img=$alongside_img ;;
        *) fail "Unknown trial image." ;;
    esac
    [[ -f $img ]] || fail "Managed image missing."
    [[ $(digest "$img") == "$image_hash" ]] || fail "Edited trial image."
}
