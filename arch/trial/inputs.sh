# shellcheck shell=bash
# Shared by build, rehearsal and install. Run the checks in the trial directory.
trial_kernel=/boot/vmlinuz-linux
trial_args='root=/dev/mapper/usbroot-root rootfstype=ext4 rootflags=errors=remount-ro rw usbroot=1 usbroot.trial=1 systemd.gpt_auto=no noresume systemd.swap=no fstab=no systemd.mount-extra=/dev/mapper/usbroot-home:/home:ext4:defaults systemd.mount-extra=/dev/mapper/usbroot-boot:/boot:ext4:defaults systemd.mount-extra=/dev/mapper/usbroot-efi:/boot/efi:vfat:defaults,nofail'

trial_menu() {
    local boot_id title='USB Recovery - experimental' id=usbroot-trial image=initramfs-linux-usbroot.img
    if [[ ${1:-} == --alongside ]]; then
        title='replugd SSD trial'
        id=replugd-ssd-trial
        image=initramfs-linux-replugd.img
    elif [[ ${1:-} == --auto ]]; then
        jq -e '.exclusive_custody == true' stage/etc/usb-root.json >/dev/null || return 1
        title='replugd automatic'
        id=replugd-auto
        image=replugd-auto/initramfs.img
    fi
    boot_id=$(jq -er '.volumes[] | select(.name=="boot") | .uuid' stage/etc/usb-root.json) || return 1
    cat <<GRUB
menuentry 'Arch Linux ($title)' --class arch --class gnu-linux --class os --id $id {
    insmod part_gpt
    insmod ext2
    search --no-floppy --fs-uuid --set=root $boot_id
    linux /vmlinuz-linux $trial_args
    initrd /$image
}
GRUB
}

trial_manifest() {
    sha256sum custom.cfg initramfs-linux-usbroot.img args stage/etc/usb-root.json "$trial_kernel" /etc/fstab
}

verify_trial_inputs() {
    # Recreate the complete list so an older or incomplete manifest cannot pass.
    trial_manifest | cmp - sums || { echo 'Trial inputs changed. Rebuild and rehearse.' >&2; return 1; }
    printf '%s\n' "$trial_args" | cmp - args || return 1
    trial_menu | cmp -s - custom.cfg || trial_menu --alongside | cmp -s - custom.cfg ||
        trial_menu --auto | cmp -s - custom.cfg || return 1
}

verify_tested_trial() {
    verify_trial_inputs || return 1
    sha256sum sums | cmp - tested || return 1
    grep -q '^TRIAL_PASSED' serial.log
}

verify_trial_mounts() {
    local item name point type mount uuid dev part disk='' profile=stage/etc/usb-root.json
    for item in root:/ home:/home boot:/boot efi:/boot/efi; do
        name=${item%:*}
        point=${item#*:}
        type=ext4
        if [[ $name == efi ]]; then type=vfat; fi
        uuid=$(jq -er --arg name "$name" '.volumes[] | select(.name == $name) | .uuid' "$profile") || return 1
        mount=$(findmnt -rn -M "$point" -o UUID,FSTYPE,FSROOT,MAJ:MIN) || return 1
        dev=${mount##* }
        [[ $mount == "$uuid $type / $dev" && $dev =~ ^[0-9]+:[0-9]+$ ]] || return 1
        part=$(readlink -e "/sys/dev/block/$dev") || return 1
        if [[ -z $disk ]]; then disk=${part%/*}; fi
        [[ ${part%/*} == "$disk" ]] || return 1
        jq -e --arg name "$name" --argjson number "$(<"$part/partition")" \
            --argjson start "$(<"$part/start")" --argjson size "$(<"$part/size")" '
            .volumes[] | select(.name == $name)
            | .number == $number and .start == $start and .sectors == $size
        ' "$profile" >/dev/null || return 1
    done
}
