# Personal OS

A live, UEFI-bootable Linux system that boots from a USB stick, runs entirely in
RAM, and can be extended at runtime by signed `.posm` modules — including
modules planned by an AI agent.

Personal OS is **not** a reskin of Debian, Ubuntu, Arch, Fedora or Alpine. The
userland, kernel configuration and boot image are assembled from upstream
sources by [Buildroot](https://buildroot.org) 2026.02.3 with a systemd userland.

```
PersonalOS-Core.iso         hybrid UEFI image (ISO9660 + GPT EFI partition)
  /boot/vmlinuz             Linux kernel
  /boot/initramfs.img       initramfs with a Rust PID 1
  /NOVA/nova-root.squashfs  read-only SquashFS (zstd) root filesystem
  /EFI/BOOT/BOOTX64.EFI     GRUB2 standalone EFI binary
```

## Status

Personal OS 0.1 is a **console system**. There is no desktop, no browser and no
GPU stack in the Core image; those belong to the `graphics` and `browser`
modules, which are not built yet. Everything below the "What is in the image"
line is implemented and covered by tests; everything above it is not, and the
release notes say so.

## Getting an ISO

The ISO is built **only on GitHub Actions**. Nothing is compiled on your
machine, and you never need WSL, Docker or QEMU locally.

1. Open the **Actions** tab and run the `iso` workflow (or push a `v*` tag).
2. Wait for the run to finish — a cold build takes roughly 40–90 minutes on a
   hosted runner.
3. Download the `PersonalOS-Core-<sha>` artifact. It contains
   `PersonalOS-Core.iso`, its `.sha256` and a `build.json` describing exactly
   what went into it.
4. Verify the checksum:

   ```powershell
   Get-FileHash .\PersonalOS-Core.iso -Algorithm SHA256
   ```

## Writing it to a USB stick

> **This erases the USB stick.** Personal OS never touches an internal disk,
> but the tool you use to write the image will: make sure you select the USB
> device, not your system drive.

On Windows, use [Rufus](https://rufus.ie) in **DD mode** (or balenaEtcher,
which always writes in DD mode) and select the downloaded `.iso`. On Linux:

```bash
sudo dd if=PersonalOS-Core.iso of=/dev/sdX bs=4M status=progress oflag=sync
```

The image is hybrid: the same file boots from a USB stick and from an optical
drive / virtual CD, because the EFI system partition is present both as GPT
partition 2 and as an El Torito EFI boot image.

## Booting

Firmware settings:

* UEFI only. Legacy BIOS/CSM is not supported.
* Secure Boot must be **off** (the image is not signed with a Microsoft key).
* Boot from the USB device. The GRUB menu offers four modes:

| Mode | Root | Changes |
| --- | --- | --- |
| Normal | SquashFS + tmpfs overlay | discarded on reboot |
| Persistent | SquashFS + overlay on the persistence partition | kept |
| Fresh | like Normal, ignoring previous persistence state | discarded |
| Safe | console only, no modules | discarded |

The normal boot logs in as `root` on tty1 and on the serial console with no
password. That is deliberate for a read-only live image and is the reason the
broker only accepts mutations from uid 0.

### Persistence

Nothing is ever formatted automatically. To enable persistence, create an
ext4 (or vfat) partition on the stick and put an empty file named
`PERSONALOS-PERSIST` in its root:

```bash
sudo mkfs.ext4 -L PERSIST /dev/sdX3
sudo mount /dev/sdX3 /mnt
sudo touch /mnt/PERSONALOS-PERSIST
sudo umount /mnt
```

The initramfs mounts every candidate partition **read-only first** and only
remounts it read-write after finding that marker, so an unrelated disk is never
modified, not even by a journal replay.

## What is in the image

* Linux kernel built from upstream source with a Personal OS fragment; no
  distribution patches.
* systemd as PID 1, with journald, networkd, logind and udev.
* A statically linked Rust PID 1 for the initramfs (`crates/initramfs`) that
  mounts devtmpfs/proc/sys, finds the SquashFS on the boot medium via loop
  devices, assembles the OverlayFS root and `switch_root`s into it.
* Five statically linked Rust services, all installed in `/usr/bin`:

  | Binary | Role |
  | --- | --- |
  | `personal` | the user-facing CLI |
  | `personalos-broker` | privileged operations broker on a unix socket |
  | `personalos-manager` | `.posm` module install/remove/list |
  | `personalos-evolve` | snapshot + transactional system mutation |
  | `personalos-agent` | AI provider configuration and planner bridge |

* `.posm` modules: plain tar archives containing `manifest.json`,
  `manifest.json.sig` (Ed25519) and a `payload/` tree. Payload paths are
  rejected if they escape the payload directory, modules are installed into a
  generation directory and activated with a symlink, and every system-type
  module must declare rollback support.

## What is *not* in the image yet

* **Graphics.** No compositor, no GPU drivers beyond kernel modesetting. The
  `graphics` module (weston + foot + mesa) is planned, not built.
* **Browser.** Firefox is not packaged by Buildroot; a `browser` module would
  ship Mozilla's official tarball. Not built.
* **AI networking.** `personal ai` can store provider credentials and plan a
  mutation offline, and `personal evolve` applies a plan through the broker.
  The agent needs network access to reach a provider, and the Core image uses
  DHCP on wired ethernet only.
* **Wi-Fi.** No firmware blobs and no wpa_supplicant in the Core image.

## Repository layout

```
crates/                 Rust workspace (all binaries static, musl)
  common/               protocol, manifests, permissions, hashing
  cli/                  the `personal` command
  broker/               privileged operations over a unix socket
  manager/              .posm packaging, install, removal
  evolve/               snapshots and transactional mutation
  agent/                AI provider config, credentials, planning
  initramfs/            Rust PID 1 for the initramfs
build/
  buildroot-external/   BR2_EXTERNAL tree: defconfig, kernel fragment,
                        GRUB menu, rootfs overlay, post-build/post-image
  initramfs/            cpio writer (newc) for the initramfs
  iso/                  xorriso assembly of the hybrid image
tests/
  boot/                 QEMU/OVMF boot tests (serial console assertions)
  build/                defconfig symbol validation against real Buildroot
  module_format/        contract tests for the .posm format
.github/workflows/
  ci.yml                fmt, clippy, cargo test, python tests
  iso.yml               cross-build, Buildroot, ISO, boot tests, artifact
```

## Building locally

You do not need to. If you want to run the parts that do not need Linux:

```bash
python -m unittest discover -s tests/module_format -v
python tests/build/check_defconfig_symbols.py \
    --buildroot /path/to/buildroot-2026.02.3 \
    --defconfig build/buildroot-external/configs/personalos_core_defconfig
```

The full build requires a Linux host and is exactly what `iso.yml` runs.

## License

MIT. See [LICENSE](LICENSE). Buildroot, the Linux kernel, systemd, GRUB and
every other component keep their own licenses; `PersonalOS-Core.build.json`
records the versions used for a given image.
