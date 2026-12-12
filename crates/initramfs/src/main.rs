//! Personal OS initramfs init.
//!
//! Runs as PID 1 from the initial ramdisk. Its entire job is:
//!
//! 1. bring up the pseudo filesystems the kernel needs (`devtmpfs`, `proc`, `sysfs`);
//! 2. find the boot medium and mount the read-only SquashFS root;
//! 3. build the writable layer, which is either a tmpfs (normal / fresh mode) or
//!    a directory on an existing persistence partition (persistent mode);
//! 4. mount the OverlayFS root and hand over to systemd.
//!
//! Safety rules encoded here:
//! * Nothing is ever formatted, written to a partition table, or mounted from an
//!   internal disk unless it carries the `/PERSONALOS-PERSIST` marker file.
//! * Fresh mode never deletes the persistence partition; it simply does not use
//!   the previous upper directory.
//! * Any failure is logged to the serial console and the kernel log, and results
//!   in a visible halt rather than a half-booted system.

#[cfg(target_os = "linux")]
mod linux;

/// Platform-independent planning helpers (unit tested on any host).
pub mod plan {
    use personalos_common::cmdline::BootMode;

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct OverlayPlan {
        pub lower: String,
        pub upper: String,
        pub work: String,
    }

    impl OverlayPlan {
        pub fn options(&self) -> String {
            format!(
                "lowerdir={},upperdir={},workdir={}",
                self.lower, self.upper, self.work
            )
        }
    }

    /// Where the writable layer lives for a given mode.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum WritableLayer {
        /// tmpfs: changes vanish on shutdown (normal and fresh mode)
        Ram,
        /// directory on the persistence partition
        Persistence,
    }

    pub fn writable_layer(mode: BootMode, persistence_found: bool) -> WritableLayer {
        match mode {
            BootMode::Persistent if persistence_found => WritableLayer::Persistence,
            BootMode::Persistent | BootMode::Fresh | BootMode::Normal => WritableLayer::Ram,
        }
    }

    /// Persistence candidates: partitions only, never whole disks, and the boot
    /// medium itself is skipped by the caller.
    pub fn partition_names(entries: impl IntoIterator<Item = (String, bool)>) -> Vec<String> {
        let mut partitions: Vec<String> = entries
            .into_iter()
            .filter(|(_, is_partition)| *is_partition)
            .map(|(name, _)| name)
            .collect();
        partitions.sort();
        partitions
    }
}

fn main() {
    #[cfg(target_os = "linux")]
    {
        linux::run();
    }
    #[cfg(not(target_os = "linux"))]
    {
        eprintln!(
            "personalos-initramfs is the Linux init process and does nothing on this host. \
             Build it for x86_64-unknown-linux-musl to get the real init."
        );
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::plan::*;
    use personalos_common::cmdline::BootMode;

    #[test]
    fn persistent_mode_uses_disk_only_when_a_partition_was_found() {
        assert_eq!(
            writable_layer(BootMode::Persistent, true),
            WritableLayer::Persistence
        );
        assert_eq!(
            writable_layer(BootMode::Persistent, false),
            WritableLayer::Ram
        );
    }

    #[test]
    fn normal_and_fresh_always_use_ram() {
        assert_eq!(writable_layer(BootMode::Normal, true), WritableLayer::Ram);
        assert_eq!(writable_layer(BootMode::Fresh, true), WritableLayer::Ram);
    }

    #[test]
    fn only_partitions_are_candidates() {
        let names = partition_names(vec![
            ("sda".to_string(), false),
            ("sdb1".to_string(), true),
            ("sda1".to_string(), true),
        ]);
        assert_eq!(names, vec!["sda1".to_string(), "sdb1".to_string()]);
    }

    #[test]
    fn overlay_options_are_well_formed() {
        let plan = OverlayPlan {
            lower: "/mnt/ro".into(),
            upper: "/mnt/persist/upper".into(),
            work: "/mnt/persist/work".into(),
        };
        assert_eq!(
            plan.options(),
            "lowerdir=/mnt/ro,upperdir=/mnt/persist/upper,workdir=/mnt/persist/work"
        );
    }
}
