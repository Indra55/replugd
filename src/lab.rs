//! The guest-to-host status protocol printed on the serial console.
//!
//! The lab host (`replugd-lab`) waits for these exact lines and the guest
//! prints them. Sharing them as constants keeps the two sides from drifting
//! and makes the whole protocol auditable in one place. The two parameterized
//! messages ("LAB synced <seq> <crc>" and "LAB failed <err>") carry runtime
//! data and are still built with `format!` at their use sites.

// Baseline (control / multipath) handshake.
pub const READY: &str = "LAB ready";
pub const REMOVED: &str = "LAB removed";
pub const RETURNED: &str = "LAB returned";
pub const EXPECTED_EIO: &str = "LAB expected EIO";
pub const RECOVERED: &str = "LAB recovered";

// Writable-scenario fault rounds.
pub const PENDING: &str = "LAB pending";
pub const REJECTED: &str = "LAB rejected";
pub const CLEARED: &str = "LAB cleared";
pub const VERIFYING: &str = "LAB verifying";
pub const REMOVED_AGAIN: &str = "LAB removed again";

// Writable teardown and inspection.
pub const UNMOUNTED: &str = "LAB unmounted";
pub const VERIFIED: &str = "LAB verified";

// USB-root trial.
pub const PROVISIONED: &str = "LAB provisioned";
pub const ROOT_MOUNTED: &str = "LAB root mounted";
pub const LIVE: &str = "LAB live";
pub const FROZEN: &str = "LAB frozen";
pub const THAWED: &str = "LAB thawed";
pub const ROOT_RECOVERED: &str = "LAB root recovered";
pub const ROOT_VERIFIED: &str = "LAB root verified";

// Volatile-cache (power) trial.
pub const DURABLE: &str = "LAB durable";
pub const VOLATILE: &str = "LAB volatile";
pub const DURABLE_GENERATION_VERIFIED: &str = "LAB durable generation verified";
