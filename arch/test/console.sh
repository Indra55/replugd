# shellcheck shell=bash
# Host-side keyboard input is confined to the synthetic QEMU console test.
: "${log:?}" "${failed:?}"
send_keys() {
    local key
    for key in "$@" ret; do
        echo "sendkey $key 40"
        sleep 0.18
    done
}
console_arm() {
    wait_for "$log" TRIAL_CONSOLE "$failed" 950
    send_keys r e a d y
}
console_approve() {
    local code
    wait_for "$log" TRIAL_CODE_ "$failed"
    code=$(grep -oE 'TRIAL_CODE_[a-f0-9]{4}' "$log" | cut -d_ -f3)
    [[ $code =~ ^[a-f0-9]{4}$ ]]
    sleep 1
    send_keys z
    sleep 1
    send_keys "${code:0:1}" "${code:1:1}" "${code:2:1}" "${code:3:1}"
}
