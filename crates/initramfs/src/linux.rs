//! Linux-specific initramfs implementation. Everything here runs as PID 1 and
//! therefore uses direct syscalls via libc: no shell, no external tools, no
//! assumptions about a userspace that does not exist yet.

use std::ffi::CString;
use std::fmt::Write as _;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use personalos_common::cmdline::{BootMode, Cmdline};

use crate::plan::{writable_layer, OverlayPlan, WritableLayer};

const MEDIA_DIR: &str = "/mnt/media";
const ROOT_DIR: &str = "/mnt/ro";
const NEWROOT_DIR: &str = "/mnt/newroot";
const PERSIST_DIR: &str = "/mnt/persist";
const RW_DIR: &str = "/mnt/rw";

const LOOP_SET_FD: libc::c_ulong = 0x4C00;
const LOOP_CLR_FD: libc::c_ulong = 0x4C01;
const LOOP_CTL_GET_FREE: libc::c_ulong = 0x4C82;

pub fn run() -> ! {
    let result = boot();
    match result {
        Ok(()) => {
            // boot() only returns after a successful exec, which cannot return.
            klog("initramfs: internal error: boot() returned");
        }
        Err(message) => {
            klog(&format!("initramfs: FATAL: {message}"));
            klog("initramfs: dropping to an idle shell-less console for inspection");
            // Keep the machine alive so the serial log is readable; the boot test
            // asserts on the FATAL line.
            loop {
                std::thread::sleep(Duration::from_secs(3600));
            }
        }
    }
    halt()
}

fn boot() -> Result<(), String> {
    klog(&format!(
        "personal-os initramfs {} starting",
        env!("CARGO_PKG_VERSION")
    ));

    mount("devtmpfs", "/dev", "devtmpfs", 0, None).or_else(ignore_busy)
        .map_err(|e| format!("mount /dev: {e}"))?;
    mount("proc", "/proc", "proc", 0, None)
        .map_err(|e| format!("mount /proc: {e}"))?;
    mount("sysfs", "/sys", "sysfs", 0, None).map_err(|e| format!("mount /sys: {e}"))?;
    mkdir_p("/run").ok();
    mount("tmpfs", "/run", "tmpfs", 0, Some("mode=0755")).or_else(ignore_busy).ok();

    let cmdline = Cmdline::parse(&read_file("/proc/cmdline").unwrap_or_default());
    let mode = cmdline.boot_mode();
    klog(&format!("initramfs: boot mode = {}", mode.as_str()));

    for dir in [MEDIA_DIR, ROOT_DIR, NEWROOT_DIR, PERSIST_DIR, RW_DIR] {
        mkdir_p(dir).map_err(|e| format!("mkdir {dir}: {e}"))?;
    }

    let (media_device, media_mount) = find_boot_medium()
        .ok_or_else(|| "boot medium not found (no ISO9660 filesystem with /NOVA/nova-root.squashfs)".to_string())?;
    klog(&format!(
        "initramfs: boot medium {media_device} mounted on {media_mount}"
    ));

    let squashfs = PathBuf::from(&media_mount).join("NOVA/nova-root.squashfs");
    if !squashfs.exists() {
        return Err(format!("{} is missing", squashfs.display()));
    }

    let loop_device = setup_loop(&squashfs).map_err(|e| format!("loop device: {e}"))?;
    mount(&loop_device, ROOT_DIR, "squashfs", libc::MS_RDONLY, None)
        .map_err(|e| format!("mount squashfs: {e}"))?;
    klog("initramfs: read-only root mounted");

    // Persistence is only used when explicitly requested by the boot mode. Fresh
    // mode deliberately ignores it and never deletes it.
    let persistence = if mode == BootMode::Persistent {
        let wanted = cmdline.persistence_spec();
        match find_persistence(wanted, &media_device) {
            Some(found) => {
                klog(&format!("initramfs: persistence partition {}", found.0));
                Some(found)
            }
            None => {
                klog("initramfs: persistence requested but not found; using RAM (changes will not survive)");
                None
            }
        }
    } else {
        None
    };

    let (upper, work) = match writable_layer(mode, persistence.is_some()) {
        WritableLayer::Persistence => {
            let base = "personalos";
            let root = PathBuf::from(PERSIST_DIR).join(base);
            let upper = root.join("upper");
            let work = root.join("work");
            fs::create_dir_all(&upper).map_err(|e| format!("create {}: {e}", upper.display()))?;
            fs::create_dir_all(&work).map_err(|e| format!("create {}: {e}", work.display()))?;
            // A stale work directory from an unclean shutdown prevents the
            // overlay from mounting. It contains only scratch data.
            clear_directory(&work).ok();
            (upper, work)
        }
        WritableLayer::Ram => {
            mount(
                "tmpfs",
                RW_DIR,
                "tmpfs",
                0,
                Some("mode=0755"),
            )
            .map_err(|e| format!("mount writable tmpfs: {e}"))?;
            let upper = PathBuf::from(RW_DIR).join("upper");
            let work = PathBuf::from(RW_DIR).join("work");
            fs::create_dir_all(&upper).map_err(|e| e.to_string())?;
            fs::create_dir_all(&work).map_err(|e| e.to_string())?;
            (upper, work)
        }
    };

    let overlay = OverlayPlan {
        lower: ROOT_DIR.to_string(),
        upper: upper.display().to_string(),
        work: work.display().to_string(),
    };
    mount("overlay", NEWROOT_DIR, "overlay", 0, Some(&overlay.options()))
        .map_err(|e| format!("mount overlay: {e}"))?;
    klog("initramfs: overlay root mounted");

    // Hand the early mounts over to the new root.
    for dir in ["/dev", "/proc", "/sys", "/run"] {
        let target = format!("{NEWROOT_DIR}{dir}");
        mkdir_p(&target).ok();
        move_mount(dir, &target).map_err(|e| format!("move mount {dir}: {e}"))?;
    }

    let state = format!(
        "{{\n  \"mode\": \"{}\",\n  \"persistence\": {},\n  \"media\": \"{}\",\n  \"upper\": \"{}\"\n}}\n",
        mode.as_str(),
        persistence.is_some(),
        media_device,
        overlay.upper
    );
    let boot_json = format!("{NEWROOT_DIR}/run/personalos/boot.json");
    mkdir_p(&format!("{NEWROOT_DIR}/run/personalos")).ok();
    fs::write(&boot_json, state).map_err(|e| format!("write {boot_json}: {e}"))?;

    // Keep the persistence partition and the boot medium reachable inside the
    // new root so modules can be installed from the USB stick and user data is
    // visible. Best effort: a failure here must not block the boot.
    if persistence.is_some() {
        let dest = format!("{NEWROOT_DIR}/run/personalos/persist");
        mkdir_p(&dest).ok();
        if let Err(e) = move_mount(PERSIST_DIR, &dest) {
            klog(&format!("initramfs: could not expose persistence at {dest}: {e}"));
        }
    }
    let media_dest = format!("{NEWROOT_DIR}/run/personalos/media");
    mkdir_p(&media_dest).ok();
    if let Err(e) = move_mount(MEDIA_DIR, &media_dest) {
        klog(&format!("initramfs: could not expose boot medium: {e}"));
    }

    sync_filesystems();
    switch_root_and_exec()
}

// ------------------------------------------------------------------ mounts ---

fn mount(
    source: &str,
    target: &str,
    fstype: &str,
    flags: libc::c_ulong,
    data: Option<&str>,
) -> io::Result<()> {
    let source = CString::new(source).map_err(|_| invalid("nul in source"))?;
    let target_c = CString::new(target).map_err(|_| invalid("nul in target"))?;
    let fstype = CString::new(fstype).map_err(|_| invalid("nul in fstype"))?;
    let data = match data {
        Some(d) => Some(CString::new(d).map_err(|_| invalid("nul in data"))?),
        None => None,
    };
    let data_ptr = data
        .as_ref()
        .map(|d| d.as_ptr() as *const libc::c_void)
        .unwrap_or(std::ptr::null());
    let rc = unsafe {
        libc::mount(
            source.as_ptr(),
            target_c.as_ptr(),
            fstype.as_ptr(),
            flags,
            data_ptr,
        )
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// `CONFIG_DEVTMPFS_MOUNT=y` makes the kernel mount devtmpfs before `/init`
/// runs, so mounting it again fails with EBUSY. That is not an error here.
fn ignore_busy(error: io::Error) -> io::Result<()> {
    if error.raw_os_error() == Some(libc::EBUSY) {
        Ok(())
    } else {
        Err(error)
    }
}

fn move_mount(from: &str, to: &str) -> io::Result<()> {
    let from = CString::new(from).map_err(|_| invalid("nul"))?;
    let to = CString::new(to).map_err(|_| invalid("nul"))?;
    let rc = unsafe {
        libc::mount(
            from.as_ptr(),
            to.as_ptr(),
            std::ptr::null(),
            libc::MS_MOVE,
            std::ptr::null(),
        )
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn umount(target: &str) -> io::Result<()> {
    let target = CString::new(target).map_err(|_| invalid("nul"))?;
    let rc = unsafe { libc::umount2(target.as_ptr(), 0) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn mkdir_p(path: &str) -> io::Result<()> {
    fs::create_dir_all(path)
}

fn clear_directory(path: &Path) -> io::Result<()> {
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let p = entry.path();
        if entry.file_type()?.is_dir() {
            fs::remove_dir_all(&p)?;
        } else {
            fs::remove_file(&p)?;
        }
    }
    Ok(())
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.to_string())
}

// ------------------------------------------------------------------- media ---

/// Try every block device as an ISO9660 filesystem. Using a content check
/// (`/NOVA/nova-root.squashfs`) instead of a label means no udev or blkid is
/// required in the initramfs.
///
/// Poll for up to 30 seconds: block devices are not all present when PID 1
/// starts. A USB stick attached through xHCI is enumerated asynchronously and
/// was observed appearing ~1s after the first scan, which made a single-pass
/// scan fail with "boot medium not found" even though the stick booted GRUB and
/// the kernel correctly. Each device is attempted once so a newly appearing
/// disk is picked up without retrying partitions that do not hold the ISO.
fn find_boot_medium() -> Option<(String, String)> {
    const TIMEOUT: Duration = Duration::from_secs(30);
    let start = Instant::now();
    let mut tried: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut next_wait_log = 2u64;

    loop {
        let mut candidates = block_devices();
        // Partitions first: the ISO filesystem lives in partition 1 of a USB stick.
        candidates.sort_by_key(|(_, is_partition, _)| !*is_partition);

        for (name, _is_partition, _) in candidates {
            let device = format!("/dev/{name}");
            if !Path::new(&device).exists() {
                continue;
            }
            if !tried.insert(name) {
                continue;
            }
            if mount(&device, MEDIA_DIR, "iso9660", libc::MS_RDONLY, None).is_ok() {
                if Path::new(MEDIA_DIR).join("NOVA/nova-root.squashfs").exists() {
                    return Some((device, MEDIA_DIR.to_string()));
                }
                let _ = umount(MEDIA_DIR);
            }
        }

        let elapsed = start.elapsed();
        if elapsed >= TIMEOUT {
            klog(&format!(
                "initramfs: boot medium not found after {}s (tried {} block devices)",
                elapsed.as_secs(),
                tried.len()
            ));
            return None;
        }
        if elapsed.as_secs() >= next_wait_log {
            klog(&format!(
                "initramfs: waiting for boot medium ({}s elapsed, {} block devices tried)",
                elapsed.as_secs(),
                tried.len()
            ));
            next_wait_log += 2;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// (name, is_partition, size_sectors)
fn block_devices() -> Vec<(String, bool, u64)> {
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir("/sys/class/block") else {
        return out;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let base = entry.path();
        let is_partition = base.join("partition").exists();
        let size = fs::read_to_string(base.join("size"))
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok())
            .unwrap_or(0);
        // Ignore loop/ram devices; only real storage can hold the image.
        if name.starts_with("loop") || name.starts_with("ram") || name.starts_with("zram") {
            continue;
        }
        out.push((name, is_partition, size));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn setup_loop(squashfs: &Path) -> io::Result<String> {
    let control = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/loop-control")?;
    let index = unsafe {
        libc::ioctl(
            std::os::unix::io::AsRawFd::as_raw_fd(&control),
            LOOP_CTL_GET_FREE as _,
        )
    };
    if index < 0 {
        return Err(io::Error::last_os_error());
    }
    let device = format!("/dev/loop{index}");

    let file = fs::File::open(squashfs)?;
    let loop_file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&device)?;
    let rc = unsafe {
        libc::ioctl(
            std::os::unix::io::AsRawFd::as_raw_fd(&loop_file),
            LOOP_SET_FD as _,
            std::os::unix::io::AsRawFd::as_raw_fd(&file) as libc::c_ulong,
        )
    };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    // Keep the backing file open; the kernel holds a reference, and closing it
    // before the mount is fine, but leaking it for the rest of PID 1's life is
    // harmless and simpler than handing ownership around.
    std::mem::forget(file);
    std::mem::forget(loop_file);
    let _ = LOOP_CLR_FD;
    Ok(device)
}

/// Find an existing partition or whole device that carries the persistence
/// marker.
///
/// Safety: every candidate is mounted **read-only first**, and only remounted
/// read-write after the `/PERSONALOS-PERSIST` marker has been found. An
/// unrelated disk therefore never receives a journal replay or any other write,
/// even if it happens to be ext4 and is probed during the scan.
///
/// Only ext4 and vfat are attempted, and nothing is ever created or formatted
/// here.
fn find_persistence(explicit: Option<&str>, media_device: &str) -> Option<(String, String)> {
    let mut candidates: Vec<String> = Vec::new();
    if let Some(spec) = explicit {
        let spec = spec.trim();
        let device = if let Some(rest) = spec.strip_prefix("/dev/") {
            format!("/dev/{rest}")
        } else {
            format!("/dev/{spec}")
        };
        candidates.push(device);
    } else {
        // Partitions first, then whole devices (a USB stick formatted without a
        // partition table is a valid persistence carrier too).
        let mut entries = block_devices();
        entries.sort_by_key(|(_, is_partition, _)| !*is_partition);
        for (name, _is_partition, size) in entries {
            if size == 0 {
                continue;
            }
            let device = format!("/dev/{name}");
            if device == media_device {
                continue;
            }
            candidates.push(device);
        }
    }

    for device in candidates {
        if device == media_device || !Path::new(&device).exists() {
            continue;
        }
        for fstype in ["ext4", "vfat"] {
            if mount(
                &device,
                PERSIST_DIR,
                fstype,
                libc::MS_RDONLY,
                None,
            )
            .is_ok()
            {
                let has_marker = Path::new(PERSIST_DIR)
                    .join("PERSONALOS-PERSIST")
                    .exists();
                if !has_marker {
                    let _ = umount(PERSIST_DIR);
                    continue;
                }
                // The marker proves this is ours; only now allow writes.
                if let Err(e) = remount_rw(PERSIST_DIR) {
                    klog(&format!(
                        "initramfs: persistence {device} is read-only ({e}); using RAM instead"
                    ));
                    let _ = umount(PERSIST_DIR);
                    continue;
                }
                return Some((device, PERSIST_DIR.to_string()));
            }
        }
    }
    None
}

/// Remount an already-mounted filesystem read-write.
fn remount_rw(target: &str) -> io::Result<()> {
    let target_c = CString::new(target).map_err(|_| invalid("nul in target"))?;
    let source = CString::new("none").map_err(|_| invalid("nul"))?;
    let rc = unsafe {
        libc::mount(
            source.as_ptr(),
            target_c.as_ptr(),
            std::ptr::null(),
            libc::MS_REMOUNT,
            std::ptr::null(),
        )
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

// ------------------------------------------------------------------ handover ---

fn switch_root_and_exec() -> Result<(), String> {
    std::env::set_current_dir(NEWROOT_DIR).map_err(|e| format!("chdir newroot: {e}"))?;
    let dot = CString::new(".").map_err(|_| "nul".to_string())?;
    let slash = CString::new("/").map_err(|_| "nul".to_string())?;
    let rc = unsafe {
        libc::mount(
            dot.as_ptr(),
            slash.as_ptr(),
            std::ptr::null(),
            libc::MS_MOVE,
            std::ptr::null(),
        )
    };
    if rc != 0 {
        return Err(format!("move newroot: {}", io::Error::last_os_error()));
    }
    if unsafe { libc::chroot(dot.as_ptr()) } != 0 {
        return Err(format!("chroot: {}", io::Error::last_os_error()));
    }
    std::env::set_current_dir("/").map_err(|e| format!("chdir /: {e}"))?;
    klog("initramfs: switching to systemd");

    let systemd = CString::new("/usr/lib/systemd/systemd").map_err(|_| "nul".to_string())?;
    let argv = [
        CString::new("systemd").unwrap(),
        CString::new("--system").unwrap(),
        CString::new("--log-target=console").unwrap(),
    ];
    let mut argv_ptrs: Vec<*const libc::c_char> = argv.iter().map(|a| a.as_ptr()).collect();
    argv_ptrs.push(std::ptr::null());
    let env = [CString::new("PATH=/usr/sbin:/usr/bin:/sbin:/bin").unwrap()];
    let mut env_ptrs: Vec<*const libc::c_char> = env.iter().map(|e| e.as_ptr()).collect();
    env_ptrs.push(std::ptr::null());

    unsafe {
        libc::execve(systemd.as_ptr(), argv_ptrs.as_ptr(), env_ptrs.as_ptr());
    }
    Err(format!("exec systemd: {}", io::Error::last_os_error()))
}

fn sync_filesystems() {
    unsafe {
        libc::sync();
    }
}

fn halt() -> ! {
    unsafe {
        libc::sync();
        libc::reboot(libc::RB_POWER_OFF);
        libc::reboot(libc::RB_HALT_SYSTEM);
    }
    loop {
        std::thread::sleep(Duration::from_secs(3600));
    }
}

// ----------------------------------------------------------------- logging ---

/// Log to the console and to the kernel ring buffer, so a boot failure is visible
/// both in QEMU's serial log and in `dmesg` later.
fn klog(message: &str) {
    eprintln!("{message}");
    if let Ok(mut kmsg) = fs::OpenOptions::new().write(true).open("/dev/kmsg") {
        let mut line = String::new();
        let _ = writeln!(line, "<6>personalos: {message}");
        let _ = kmsg.write_all(line.as_bytes());
    }
}

fn read_file(path: &str) -> Option<String> {
    fs::read_to_string(path).ok()
}
