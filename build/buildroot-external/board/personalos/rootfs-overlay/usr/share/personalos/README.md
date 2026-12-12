# Personal OS 0.1 (Core)

Personal OS is a live Linux system that boots from a USB stick or a virtual
machine and does not need to touch the disk of the machine it runs on.

## What is in the Core image

* Linux kernel (longterm/latest from Buildroot 2026.02.3)
* systemd 258.7 as init, with `systemd-sysext`
* A read-only SquashFS root, assembled on top of a writable OverlayFS layer
* `personal`, the command line, plus `personalos-broker`, `personalos-agent`,
  `personalos-evolve` and `personalos-manager`
* Wired networking with DHCP, Wi-Fi drivers and firmware, `iwctl`/`wpa_cli`
* Bash, util-linux, e2fsprogs, dosfstools, nano, pciutils, usbutils

There is **no graphical environment in the core image**. Graphics, the browser
and the AI interface are separate `.posm` modules so that the base image stays
small and auditable.

## Boot modes

The GRUB menu offers three entries:

| Mode | Writable layer | Survives a reboot? |
| --- | --- | --- |
| Personal OS (normal) | RAM | no |
| Personal OS (persistent) | partition with `/PERSONALOS-PERSIST` | yes |
| Personal OS (fresh) | RAM, ignores previous state | no |

Persistent mode only uses a partition that already contains the marker file
`/PERSONALOS-PERSIST` at its root. Personal OS never formats a disk, never
creates a partition table and never writes to an internal disk that lacks the
marker.

## Safety model

* The AI never gets a shell and never runs as root. It can only propose typed
  operations, which the broker classifies by risk.
* Level 4 and dangerous operations need a confirmation token derived from the
  exact operation.
* Every mutation is applied by the Evolution Engine as a transaction: the
  previous file contents are snapshotted first, and a failed health check is
  rolled back automatically.
* API keys live in `/var/lib/personalos/secrets/ai/` (directory 0700, file
  0600), outside the broker's readable allowlist. They are never written to the
  configuration tree and are redacted from error messages.

## AI providers

Personal OS is bring-your-own-provider:

```sh
personal ai provider add --id my-provider --name "My Provider" \
    --kind openai_compatible --endpoint https://api.example.com/v1 \
    --model my-model
personal ai key set my-provider        # reads the key from stdin
personal ai test my-provider
personal evolve "change the theme to silver"
```

Supported wire formats: OpenAI-compatible chat completions and the Anthropic
Messages API. Any other provider can be reached through an OpenAI-compatible
gateway.

## Modules

`.posm` modules are plain tar archives with a signed `manifest.json`, the
signature `manifest.json.sig` and a `payload/` tree. Inspect one with:

```sh
tar tvf module.posm
personal module install module.posm
personal module enable <id>
```

Installing never activates a module; activation re-hashes the installed files
and refuses to proceed if they changed.

## Snapshots

```sh
personal snapshot create before-my-change
personal snapshot list
personal snapshot restore <id>
```

The state directory is `/var/lib/personalos` (in RAM unless you booted in
persistent mode).
