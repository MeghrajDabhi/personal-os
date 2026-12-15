# Boot path notes

These notes record behaviour observed on real boots, not intentions. Every quote
below comes from a serial log captured by `tests/boot/qemu_boot_test.py`.

## GRUB's embedded config is executed one command at a time

`board/personalos/grub-embedded.cfg` is embedded into the standalone EFI binary
with `grub-mkimage -c`. On the image this project ships, GRUB executes that file
as a sequence of plain commands: comments and control flow are **not**
interpreted. A boot from the core ISO printed, per line:

```
Unknown command `#'.
Unknown command `if'.
Unknown command `fi'.
Unknown command `for'.
Unknown command `done'.
```

The consequences were subtle and worth remembering:

- CD boot appeared to work. The `configfile /boot/grub/grub.cfg` line inside the
  `if` block was executed anyway, against the current root — which happens to be
  `(cd0)` when the firmware loads the El Torito image.
- USB boot did not work. The current root there is the EFI System Partition,
  which has no `/boot/grub/grub.cfg`; GRUB fell through to `grub>` with
  `Personal OS: boot menu not found on this medium.`

The config therefore contains plain commands only:

```
insmod part_gpt
insmod part_msdos
insmod iso9660
insmod fat
insmod search_fs_file
insmod search_label
search --no-floppy --file /boot/grub/grub.cfg --set=root
search --no-floppy --label PERSONALOS --set=root
configfile /boot/grub/grub.cfg
```

`tests/build/check_grub_embedded.py` fails the build if a `#` comment or a
script keyword reappears in that file, and `.github/workflows/ci.yml` runs it on
every push.

## What the two media actually look like

| Path | Device GRUB boots from | Where the menu lives |
| --- | --- | --- |
| CD/DVD (El Torito) | appended ESP image, partition 2 | ISO9660 `/boot/grub/grub.cfg` |
| USB (GPT) | ESP, partition 2 | ISO9660 partition 1, same path |

Both cases are resolved by searching for the menu *file* rather than trusting
the default root, which is why the search is file-first and label-second.

## systemd must not own the directory that holds boot state

The first working CD boot printed the marker with the wrong value:

```
PERSONALOS_BOOT_OK mode=unknown
```

`personalos-broker.service` declared `RuntimeDirectory=personalos`. systemd
deletes a runtime directory recursively when the unit stops — including a
restart, and the broker restarts every two seconds because its sandbox lists
`/run/media` in `ReadWritePaths=` while that directory did not exist:

```
personalos-broker.service: Failed to set up mount namespacing: /run/media: No such file or directory
personalos-broker.service: Main process exited, code=exited, status=226/NAMESPACE
```

The deletion removed `/run/personalos/boot.json`, which the initramfs writes
before `switch_root`, and it would also have removed the mounted persistence and
boot-media directories. The unit now has no `RuntimeDirectory=`; the directory
is declared in `usr/lib/tmpfiles.d/personalos.conf` together with `/run/media`,
so it belongs to the OS rather than to a service that can crash.

`tests/build/check_runtime_state.py` fails CI if any unit again claims a
`RuntimeDirectory=` that contains `/run/personalos`, or if tmpfiles stops
declaring the directories sandboxed units need.

The marker also lost its `ConditionPathExists=` and now reports
`PERSONALOS_BOOT_STATE missing …` on the console, so a future failure names its
cause instead of hiding behind `mode=unknown`.

## A defconfig line is not a configured feature

`nova_defconfig` asked for `BR2_PACKAGE_MESA3D_GALLIUM_DRIVER_LLVMPIPE=y`. That
symbol `depends on BR2_PACKAGE_MESA3D_LLVM`, which the defconfig never enabled,
so Kconfig silently discarded it. The build still produced a Mesa, just one
without any software rasteriser — and sway needs one on a KMS device with no GPU
acceleration.

The image now uses `softpipe`, the same Gallium software path without LLVM, and
`.github/workflows/nova-iso.yml` runs
`tests/build/check_generated_config.py --config build/output-nova/.config`
after `make nova_defconfig`. It reads the generated `.config` and fails if any
of the symbols in `tests/build/nova_required_config.txt` is not `y`, so the
next silently dropped dependency is a red build instead of a black screen.

## Kernel fragment path

`nova_defconfig` used to reference `board/nova/kernel.fragment`, a file that was
never created. Buildroot only reports that after the toolchain is built:

```
Kconfig file or fragment '.../board/nova/kernel.fragment' for 'linux' does not exist
make: *** [linux/linux.mk:688: .../board/nova/kernel.fragment] Error 1
```

Both defconfigs now share `board/personalos/kernel.fragment`, and
`tests/build/check_defconfig_symbols.py` resolves every
`$(BR2_EXTERNAL_PERSONALOS_PATH)/...` reference against the tree before the
build starts.

## USB storage is enumerated after PID 1 starts scanning

The first UEFI USB/GPT boot reached GRUB, loaded the kernel and started the
initramfs, then failed:

```
initramfs: boot mode = normal
/dev/sr0: Can't open blockdev
initramfs: FATAL: boot medium not found (no ISO9660 filesystem with /NOVA/nova-root.squashfs)
```

The USB disk appeared in the kernel log only afterwards:

```
[    2.614085] scsi 6:0:0:0: Direct-Access     QEMU     QEMU HARDDISK
[    2.640932]  sda: sda1 sda2 sda3
```

`find_boot_medium()` used to scan `/sys/class/block` once, at about 1.6s, and
give up. It now polls for up to 30 seconds, attempting each newly appearing
block device once, and logs how long it has waited. The ISO's GPT partition 1
is the ISO9660 filesystem and partition 2 is the EFI System Partition.

## Firefox needs GTK3's X11 GDK symbols even on Wayland

With sway rendering through softpipe and the Wayland socket ready, Firefox
still exited immediately:

```
XPCOMGlueLoad error for file /opt/firefox/libxul.so:
/opt/firefox/libxul.so: undefined symbol: gdk_x11_display_get_xdisplay
Couldn't load XPCOM.
NOVA_CONSOLE_EXITED status=255
```

`nova_defconfig` did ask for `BR2_PACKAGE_LIBGTK3_X11=y`, but that backend
`depends on BR2_PACKAGE_HAS_LIBGL`. Mesa's GLX option is what selects
`BR2_PACKAGE_HAS_LIBGL`, and the defconfig only enabled EGL and GLES. Kconfig
therefore dropped the X11 backend a second time without a warning. The image
now enables `BR2_PACKAGE_MESA3D_OPENGL_GLX=y`, and both
`BR2_PACKAGE_LIBGTK3_X11` and `BR2_PACKAGE_HAS_LIBGL` are asserted by
`tests/build/check_generated_config.py`.
