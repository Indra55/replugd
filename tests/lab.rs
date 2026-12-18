use std::process::Command;

const LAB: &str = env!("CARGO_BIN_EXE_replugd-lab");

#[test]
fn rejects_paths_flags_and_unknown_modes_before_launch() {
    for args in [
        vec![],
        vec!["/dev/sda"],
        vec!["control", "/dev/sda"],
        vec!["multipath", "-drive", "file=/dev/sda"],
        vec!["write"],
        vec!["root", "/dev/sda"],
        vec!["provision"],
        vec!["inspect-root"],
        vec!["writable", "--config", "/dev/sda"],
    ] {
        let output = Command::new(LAB).args(args).output().unwrap();
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("usage:"));
    }
}

#[test]
fn guest_refuses_normal_host_execution() {
    let output = Command::new(env!("CARGO_BIN_EXE_guest")).output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("VM init only"));
}

#[test]
#[ignore = "boots two disposable QEMU guests with the running Arch kernel"]
fn compare_same_outage_with_and_without_multipath() {
    for mode in ["control", "multipath"] {
        trial(mode);
    }
}

#[test]
#[ignore = "runs six five-second faults and a clean inspection guest"]
fn writable() {
    trial("writable");
}

#[test]
#[ignore = "runs the repeated-fault sequence in one guest"]
fn stress() {
    trial("stress");
}

#[test]
#[ignore = "requires QEMU blklogwrites"]
fn volatile_cache_loss() {
    trial("power");
}

#[test]
#[ignore = "boots a provisioner, a USB root and an inspector"]
fn root_and_session() {
    trial("root");
}

#[test]
#[ignore = "crashes the guest after a witnessed sync and checks journal recovery on a copy"]
fn crash_after_sync() {
    trial("crash");
}

fn trial(mode: &str) {
    let output = Command::new(LAB).arg(mode).output().unwrap();
    println!("{mode} events\n{}", String::from_utf8_lossy(&output.stdout));
    println!(
        "{mode} diagnostics\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.status.success(),
        "{mode} failed with {}",
        output.status
    );
}
