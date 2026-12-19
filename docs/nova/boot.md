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

## A green boot test was hiding a dead terminal and an unmapped browser

The run on `fba2b78` printed `PERSONALOS_BOOT_OK`, `NOVA_WAYLAND_READY` and
`NOVA_CONSOLE_ALIVE`, and exited zero. Its `desktop.png` nevertheless showed
only this text on a dark screen:

```
error: foot: invalid locale, and failed to find a fallback
```

The serial log carried foot's own diagnostics just before Firefox's warnings:

```
 err: main.c:440: setlocale() failed. The most common cause is that the configured locale is not available, or has been misspelled
 err: main.c:497: invalid locale, and failed to find a fallback
```

glibc starts with only the `C`/`POSIX` character set unless locale data is
generated, and `nova-session` did not set a UTF-8 locale either. foot refuses
to run in that state; Firefox and GTK fell back to `C` with warnings. The
screenshot only showed foot's fatal message because the old
`nova-open-console` waited a fixed 15 seconds, checked `kill -0` (which also
succeeds for an unreaped zombie), and emitted `NOVA_CONSOLE_ALIVE` without
checking that Firefox had a mapped window. The boot test then asked for the
screendump immediately, before the console UI existed.

The fix is threefold:

- `nova_defconfig` sets `BR2_GENERATE_LOCALE="C.UTF-8"`, `etc/locale.conf`
  and `nova-session` export `LANG=C.UTF-8`/`LC_ALL=C.UTF-8`, and
  `tests/build/nova_required_config.txt` asserts the generated `.config`
  actually kept `BR2_GENERATE_LOCALE=C.UTF-8`.
- `nova-open-console` polls sway's IPC tree over its own socket with
  `/usr/bin/swaymsg -s "$sock" -r -t get_tree`. It reports
  `NOVA_TERMINAL_WINDOW` only when an `app_id` of `foot` is present,
  `NOVA_CONSOLE_WINDOW_MAPPED` only when Firefox's window exists, waits five
  more seconds for the first frame, and only then prints `NOVA_CONSOLE_ALIVE`.
  Missing windows produce `NOVA_TERMINAL_MISSING` or
  `NOVA_CONSOLE_NO_WINDOW` instead.
- `.github/workflows/nova-iso.yml` requires `NOVA_TERMINAL_WINDOW`,
  `NOVA_CONSOLE_WINDOW_MAPPED` and `NOVA_CONSOLE_ALIVE` as boot markers, so
  the test fails if either the terminal or the browser never maps a window.

A second false positive was still possible after that fix: Firefox maps a
`New Tab` window before it requests the console URL, so a fixed sleep could
capture a screenshot of an empty browser. `nova-open-console` now polls sway's
tree until Firefox's window title starts with `NOVA` (the page's
`<title>NOVA</title>`), lets the software renderer paint, and emits
`NOVA_CONSOLE_PAGE_READY` before `NOVA_CONSOLE_ALIVE`. The workflow requires
that marker too, so the screenshot can only be captured after the console
document has loaded.

## VirtualBox needs EFI firmware, and VMSVGA needs vmwgfx

The ISO deliberately has no BIOS/CSM path. A VirtualBox VM left on its default
BIOS firmware prints `FATAL: No bootable medium found!` even though the same
ISO boots under QEMU/OVMF. The VM must use EFI:

- Settings -> System -> Motherboard -> enable **Enable EFI (special OSes only)**
- 4096 MB RAM, 2 CPUs, VT-x/AMD-V enabled
- Display -> VMSVGA (the VirtualBox default), 128 MB video memory
- attach the ISO to the optical drive and boot it first

This was verified on the development machine with VirtualBox 7.2.24 and the
Core ISO (`firmware=efi64`, VMSVGA, UART file). The guest reached
`PERSONALOS_BOOT_OK mode=normal` after 25 seconds, and a VirtualBox screenshot
showed the Personal OS banner and `personalos login:` on the virtual screen.

The pre-fix NOVA-OS.iso (`be096d8`) printed `PERSONALOS_BOOT_OK
mode=normal`, then `NOVA_DRM_MISSING` after 55 seconds. VBoxVGA is not a usable
fallback here: VirtualBox's EFI firmware crashed before the guest started, so
VMSVGA is the tested VirtualBox path.

VirtualBox's default VMSVGA adapter is driven by Linux's `vmwgfx`, not by
`vboxvideo`. The image previously loaded only `bochs` and `vboxvideo`, so a
VMSVGA guest booted the kernel but never got `/dev/dri/card0`. The shared
kernel fragment now enables `CONFIG_DRM_VMWGFX=m`, and
`modules-load.d/nova-graphics.conf` loads `vmwgfx` as well as `bochs` and
`vboxvideo`.

Loading `vmwgfx` was necessary but not sufficient. On the `e6979a3` NOVA
ISO in VirtualBox, `vmwgfx 2.21.0` initialized minor 0, `/dev/dri/card0`
appeared and `NOVA_DRM_READY` was printed, but sway still failed:

```
libEGL warning: Not allowed to force software rendering when API explicitly selects a hardware device.
vmwgfx: driver missing
libEGL warning: egl: failed to create dri2 screen
[wlr] Failed to initialize EGL
[sway/server.c:255] Failed to create renderer
NOVA_WAYLAND_MISSING
```

The image has Mesa 26.0.1 built with the `softpipe` and `virgl` Gallium
drivers only; `/usr/lib/dri` contains `kms_swrast_dri.so`, `swrast_dri.so`
and `virtio_gpu_dri.so`, but no `vmwgfx_dri.so` (Buildroot's SVGA driver is
off). On QEMU's bochs device Mesa falls back to kms_swrast; on vmwgfx its
loader insists on the missing vmwgfx driver.

`nova-session` now reads the DRM driver name from
`/sys/class/drm/card0/device/uevent` and exports
`MESA_LOADER_DRIVER_OVERRIDE=kms_swrast` only when it is `vmwgfx`. This was
verified live over the VirtualBox serial console on the booted `e6979a3` ISO:
with the override, sway reported `NOVA_WAYLAND_READY socket=wayland-1`, foot
mapped, Firefox loaded `http://127.0.0.1:8787/` (`GET /`, `/style.css`,
`/app.js`, `/api/status` all 200), and the screenshot taken right after showed
the NOVA console UI beside the terminal. That screenshot was taken too early to
catch Firefox's delayed Terms of Use modal, described below.

A full VirtualBox UEFI/VMSVGA boot of the `404e890` NOVA ISO reached the
desktop and printed `NOVA_WAYLAND_READY`, `NOVA_TERMINAL_WINDOW`,
`NOVA_CONSOLE_WINDOW_MAPPED`, `NOVA_CONSOLE_PAGE_READY` and
`NOVA_CONSOLE_ALIVE`; its screenshot at 120 seconds showed the NOVA console
behind a large `Welcome to Firefox` modal ("By continuing, you agree to the
Firefox Terms of Use..."). The modal appeared roughly 80 seconds after Firefox
started, so a probe that only observed the first 20 seconds saw the console
clean. On VMSVGA, sway also logs bursts of `connector Virtual-1: Atomic commit
failed: Device or resource busy` / `Page-flip failed on output Virtual-1`
while the screen keeps updating; they are noisy but did not prevent the UI from
painting or responding.

### Firefox's first-run Terms of Use modal covers the console

The image fetches Mozilla's official Firefox tarball at build time (162.0.1
for the `404e890` run), whose defaults in `browser/omni.ja`
(`browser/app/profile/firefox.js`) are:

```js
pref("termsofuse.bypassNotification", false);
pref("browser.preonboarding.enabled", true);
pref("browser.aboutwelcome.enabled", true);
```

A fresh profile therefore shows the Terms of Use modal on top of the NOVA
console some 70–85 seconds after launch, blocking the user until they click
Continue. `post-build.sh` now writes
`/opt/firefox/defaults/pref/nova.js` next to Mozilla's `channel-prefs.js`; this
file is loaded before any profile exists. It sets
`termsofuse.bypassNotification=true`, `browser.preonboarding.enabled=false` and
`browser.aboutwelcome.enabled=false`, and disables the data-policy banner,
telemetry upload, default-browser check, update prompts and compact-mode switch
(`datareporting.policy.*`, `toolkit.telemetry.enabled`,
`app.shield.optoutstudies.enabled`, `browser.shell.checkDefaultBrowser`,
`browser.startup.homepage_override.mstone`, `app.update.enabled`,
`browser.compactmode.auto.threshold`). `.github/workflows/nova-iso.yml` asserts
the file is in the Buildroot target directory before collecting the ISO.

This was verified live on the booted `404e890` ISO in VirtualBox: the pref file
was written, the profile directory was removed
(`/root/.config/mozilla/firefox/<id>.default-release`, not `~/.mozilla`), and
`nova-session.service` was restarted. Screenshots at 30, 60 and 90 seconds
after the new desktop came up showed only the terminal and the NOVA console
with a single `NOVA` tab — past the time when the unmodified fresh profile had
shown the Terms of Use modal. Firefox still needs ~60 seconds under
`kms_swrast` before its first frame is fully painted in VirtualBox.

The override must stay conditional. Run `49815890139` exported it
unconditionally and failed the QEMU boot test with `DRI2: failed to get
compatible render device`, because bochs has no render node and its normal
software fallback is what works. The same run produced a valid ISO artifact,
so the failure was isolated to the boot test's QEMU graphics path. The final
image logs `NOVA_DRM_DRIVER driver=<name>` so the selected path is visible in
the serial evidence.

### Final VirtualBox verification of the shipped ISO

The `ed182d0` NOVA ISO from Actions run `50012351329` is the artifact under
`NOVA-ISO/NOVA-OS.iso` (261,924,864 bytes, SHA-256
`28edff992db29a59de7cd4e68d9c573bfce256dd9df837020e1b4351461e10a4`). It was
booted in VirtualBox 7.2.24 with EFI (`efi64`), 4096 MB RAM, 2 CPUs, 128 MB
video memory, VMSVGA graphics and the ISO on a SATA DVD drive. The serial log
showed `NOVA_DRM_DRIVER driver=vmwgfx`, `NOVA_WAYLAND_READY`,
`NOVA_TERMINAL_WINDOW`, `GET /`, `/app.js`, `/style.css` and `/api/status` all
200, then `NOVA_CONSOLE_WINDOW_MAPPED`, `NOVA_CONSOLE_PAGE_READY` and
`NOVA_CONSOLE_ALIVE` at 57 seconds, with no atomic-commit errors in that run.
Screenshots at 60, 120, 210 and 300 seconds showed the foot terminal beside the
NOVA console (single `NOVA` tab, "no provider configured") and no Firefox
first-run modal.

**Use EFI firmware in VirtualBox.** The ISO is UEFI-only (GRUB2 EFI plus an
appended FAT ESP); a VirtualBox VM left on its default BIOS firmware will not
boot it. Set System → Enable EFI (or create the VM with `--firmware efi64`)
before starting.

The same run's QEMU boot test (`--accel tcg --vga std`) failed on the console
page-title marker: the guest booted and served `GET /` at 69 seconds, but under
bochs software rendering Firefox did not request `/style.css` and `/app.js`
until about 497 seconds, longer than the 120-second title wait in
`nova-open-console` at that commit. `nova-open-console` now waits up to 600
seconds for the `NOVA` window title so the QEMU test can observe the page
instead of reporting a false `NOVA_CONSOLE_PAGE_MISSING`; the VirtualBox
artifact above was built before that wait-only change and does not include it.

## Input devices need the libinput backend listed in `WLR_BACKENDS`

wlroots compiles and starts only the backends named in `WLR_BACKENDS`.
`nova-session` exported `WLR_BACKENDS=drm`: sway created the KMS/GLES2
renderer and mapped windows, but no libinput backend was ever built. The
kernel had `/dev/input/event*` devices and udev populated `/dev/input/by-id`,
yet sway's seat had no pointer or keyboard, so the pointer did not move and
typing did nothing while the desktop still appeared. On the `ed182d0` ISO,
`swaymsg -t get_inputs -r` returned `[]`.

The committed `nova-session` exports `WLR_BACKENDS=drm,libinput`. After the
Wayland socket exists it polls sway IPC `get_inputs` for up to 30 seconds and
prints `NOVA_INPUT_READY` only when the JSON contains both
`"type": "pointer"` and `"type": "keyboard"`; otherwise it prints
`NOVA_INPUT_MISSING`. The QEMU boot test requires `NOVA_INPUT_READY`.

Run `50295852644` (commit `0ec2c18`) printed `NOVA_INPUT_READY` in both boots:

- QEMU/OVMF with bochs graphics (`--accel tcg --vga std`), in the CI boot
  test's `serial-normal.log`.
- A fresh VirtualBox 7.2.24 VM with EFI64, VMSVGA and PS/2 keyboard and
  mouse (`--mouse ps2 --keyboard ps2`).

The VirtualBox boot also proved keyboard events end to end. Sending
Super+Return with `VBoxManage controlvm ... keyboardputscancode` opened a new
foot window through sway's `bindsym $mod+Return exec /usr/bin/foot`. Typing
`nova-wifi status` and `ip -4 -o addr show` with `keyboardputstring` plus
Return displayed their output in that window. The screenshot captured at 127
seconds showed the original terminal, the NOVA console UI in Firefox and the
new terminal with those commands and their answers.

## VirtualBox's Am79C973 NIC needs pcnet32; VirtualBox does not emulate Wi-Fi

The `ed182d0` NOVA ISO from run `50012351329` had only `lo` (and `sit0`) in a
VirtualBox VM with the Am79C973 (PCnet-FAST III) NIC: the kernel fragment
enabled `e1000`/`e1000e` for QEMU but not `CONFIG_PCNET32`. The fragment now
builds `CONFIG_PCNET32=y` (and `CONFIG_VMXNET3=m`). `nova-session` polls for up
to 90 seconds for a non-`lo` interface with a non-link-local IPv4 address and
prints `NOVA_NETWORK_READY iface=<name> addr=<cidr>`; if none appears it
prints `NOVA_NETWORK_MISSING`. The QEMU boot test requires the READY marker.

On the `0ec2c18` ISO:

- VirtualBox 7.2.24 with `--nic1 nat --nictype1 Am79C973` logged
  `pcnet32: PCnet/FAST III 79C973`, `enp0s3: link up, 100Mbps, full-duplex`
  and `NOVA_NETWORK_READY iface=enp0s3 addr=10.0.2.15/24`; `ip -4 -o addr
  show` in the guest listed `enp0s3 inet 10.0.2.15/24 ... dynamic`.
- QEMU CI boot (`e1000e`) logged `NOVA_NETWORK_READY iface=enp0s2
  addr=10.0.2.15/24`.

VirtualBox does not emulate a Wi-Fi adapter and cannot pass the host's
integrated wireless card into a guest (the development machine has an
integrated Intel Wi-Fi 6E AX211, not a removable PCI card). Inside VirtualBox
use the emulated wired NIC on NAT or bridged networking; there is no Wi-Fi to
configure in the VM. The `nova-wifi` "no interface found" message states this.

### Wi-Fi support for physical hardware

The Wi-Fi stack in the image is for real adapters:

- `kernel.fragment` builds `cfg80211`/`mac80211` and chipset drivers as
  modules: Intel `iwlwifi` with `iwlmvm` and `iwlmld` (AX2xx/AX211 Wi-Fi 6/6E
  and Wi-Fi 7), Realtek `rtw88` (`8822BE/BU/CE/CU`, `8723DE/DU`,
  `8821CE/CU/AU`, `8812AU`, `8814AE/AU`) and `rtw89` (`8851BE/BU`,
  `8852AE/AU/BE/BU/BTE/CE/CU`, `8922AE`), MediaTek `mt7921e/u`, `mt7925e/u`,
  `mt76x2e/u`, `mt76x0e/u` and `mt7601u`, Qualcomm Atheros `ath9k` (PCI and
  `ath9k_htc`), `ath10k` PCI, and Broadcom `brcmfmac` (PCIe and USB).
- `nova_defconfig` enables `linux-firmware` options for every one of those
  families plus `wireless-regdb` (`regulatory.db`), and builds
  `wpa_supplicant` 2.11 with nl80211, `wpa_cli`, `wpa_passphrase` and the WPA3
  options (`SAE`, `OWE`, `DPP`, `SUITEB`). `board/nova/busybox.fragment`
  enables BusyBox's `rfkill` applet.
- `30-wireless.network` matches `Type=wlan` and runs DHCP through
  `systemd-networkd` once associated. `nova-wifi` (in the NOVA image) manages
  a private `wpa_supplicant` under `/run/nova-wifi` (stop stock
  `wpa_supplicant.service`, unblock the radio, scan with `iw scan`, join
  WPA/WPA2/WPA3-Personal or open networks, wait for IPv4). Commands:
  `nova-wifi list`, `nova-wifi status`, `nova-wifi connect SSID [PASSWORD]`,
  `nova-wifi disconnect`.

Run `50295852644` asserted before boot that the target contained `nova-wifi`,
`iw`, `ip`, `wpa_supplicant`, `wpa_cli`, `wpa_passphrase`,
`30-wireless.network`, a BusyBox `.config` with `CONFIG_RFKILL=y`, and the
firmware files `regulatory.db`, `intel/iwlwifi/iwlwifi-ty-a0-gf-a0*.ucode`,
`iwlwifi-cc-a0-*.ucode`, `iwlwifi-Qu-*.ucode`, `rtw88/rtw8822b_fw.bin`,
`rtw89/rtw8852c_fw.bin`, MediaTek MT7961/MT7922/MT7925 RAM code files,
`ath10k/QCA6174`, `ath10k/QCA9377`, `ath9k_htc/htc_9271-*.fw` and
`brcm/brcmfmac43*.bin`. `nova-wifi` was also stub-tested (scan parsing, status,
short passphrase rejection, missing-interface message) and run in the
VirtualBox guest: `nova-wifi status` printed "Wi-Fi: no interface found" and
the VirtualBox explanation, while `ip` showed `enp0s3` with DHCP.

Real Wi-Fi association was not exercised: VirtualBox has no emulated Wi-Fi
device and the development host's wireless card cannot be attached to it, so
actual radio firmware loading, scanning and WPA/WPA3 joining still need a boot
on physical hardware with a supported adapter.

### `0ec2c18` ISO verification (run `50295852644`)

The artifact installed as `NOVA-ISO/NOVA-OS.iso` is from successful Actions
run `50295852644` (commit `0ec2c18`): 303,118,336 bytes, SHA-256
`fe63ff22992637f192a22df7b89ce8b0db6850b2ba08362401f035d9d6a17f0b` (the
included `NOVA-OS.iso.sha256` matches). The run passed the generated-config
assertions, kernel fragment check, firmware/network presence assertions and the
QEMU boot test.

That ISO was booted in VirtualBox 7.2.24 with EFI64, 4096 MB RAM, 2 CPUs,
VMSVGA with 128 MB video memory, an Am79C973 NIC on NAT, PS/2 input and a UART
file. The serial log recorded:

```
NOVA_SESSION_STARTING
NOVA_DRM_READY
NOVA_DRM_DRIVER driver=vmwgfx
PERSONALOS_BOOT_OK mode=normal
NOVA_WAYLAND_READY socket=wayland-1
NOVA_INPUT_READY
NOVA_NETWORK_READY iface=enp0s3 addr=10.0.2.15/24
NOVA_TERMINAL_WINDOW
nova-ai: GET / -> 200
nova-ai: GET /style.css -> 200
nova-ai: GET /app.js -> 200
nova-ai: GET /api/status -> 200
nova-ai: GET /api/snapshots -> 200
NOVA_CONSOLE_WINDOW_MAPPED pid=242
NOVA_CONSOLE_PAGE_READY
NOVA_CONSOLE_ALIVE pid=242
```

`NOVA_CONSOLE_ALIVE` arrived at 100 seconds. The first screenshots (60, 90 and
120 seconds) still showed Firefox's white loading page with "Waiting for
127.0.0.1...", because Firefox parses the title before its first painted
frame. By 127 seconds the NOVA console UI was fully visible beside the
terminal (NOVA header, provider prompt, request box, Pending change and
History panels) and the injected-keyboard test had opened the extra terminal
described above. The console stayed displayed through the 360-second
screenshot. VirtualBox still logged 12 lines of `connector Virtual-1: Atomic
commit failed: Device or resource busy` / `Page-flip failed on output
Virtual-1` during the run; they were noisy but did not prevent painting or
keyboard input.

The CI boot test's QEMU screenshot has a similar timing limit that is more
visible under TCG: `NOVA_CONSOLE_ALIVE` appeared at about 96 seconds and the
screenshot taken immediately afterwards shows the terminal and Firefox still
on its white "Waiting for 127.0.0.1..." page, even though the same boot then
served `/style.css` and `/app.js`. This is the test's screenshot being
requested before the software-rendered first paint; the VirtualBox boot above
shows the console UI painted.
