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
