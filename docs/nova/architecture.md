# NOVA architecture: capability map

Status legend: **done** = implemented and verified in CI; **partial** = interface
exists but a piece is missing; **planned** = designed only.

## 1. Language-agnostic engineering

| Piece | Status | Notes |
| --- | --- | --- |
| Extension ABI independent of language | done | wire protocol over a Unix socket; any language that can write JSON + read a socket can implement an extension |
| Engine builds a given source tree | done | `nova-create apply` drives `cargo` today; the runner is a command list, so another toolchain is a manifest/plan change |
| Toolchain provisioning in an isolated env | planned | today the CI runner provides the compiler; on-device toolchains belong to the Builder module |

The engine does not hard-code Rust: it invokes a build command recorded in the
plan and then runs the produced binary. The first extension is Rust because the
host and ABI are Rust; a Python or C++ extension only needs to speak the ABI.

## 2. System-wide modification

| Piece | Status | Notes |
| --- | --- | --- |
| Transactional file changes with snapshots | done | `personalos-evolve` (existing) |
| Extension lifecycle with generations | done | `nova-create` (this milestone) |
| Kernel/boot changes | planned | must go through QEMU verification before hardware |

## 3. New applications

| Piece | Status | Notes |
| --- | --- | --- |
| Build + test + isolate + activate a new executable | done | proven with the taskbar |
| Launcher integration | partial | launcher list is host-provided; desktop-side registration is not written |
| Packaging for the running OS | planned | `.posm` modules already have signing/installation; a graphics module must ship the shell |

## 4. New graphical components

| Piece | Status | Notes |
| --- | --- | --- |
| Rendering surface + animation model | done | extension draws premultiplied RGBA, host owns presentation |
| Layer-shell presentation on Wayland | planned | next milestone; sway/wlroots is available in the Buildroot tree |
| Input delivery from a real compositor | planned | headless input works; pointer/keyboard from Wayland is not wired |

## 5. Animation and interaction

| Piece | Status | Notes |
| --- | --- | --- |
| Time-based animation with easing | done | unit-tested monotonic entrance/exit |
| Frame-accurate behavioural assertions | done | alpha energy + top row per frame |
| Global effects (window open, cube, etc.) | planned | needs a compositor that owns window geometry |

## 6. Boot screens

| Piece | Status | Notes |
| --- | --- | --- |
| Bootloader menu themes | partial | GRUB menu exists; no theme assets |
| Custom boot animation service | planned | requires the graphics stack and a splash unit |
| Bootloader/kernel modification workflow | planned | QEMU gate + snapshot + rollback required first |

## 7. Startup architecture

| Piece | Status | Notes |
| --- | --- | --- |
| systemd units for the broker/marker | done | existing image |
| Session/compositor startup | planned | part of the graphics module |
| Environment selection at boot | planned | GRUB entry + profile file |

## 8. User-created environments (work / game / research)

| Piece | Status | Notes |
| --- | --- | --- |
| Declarative environment profile | planned | fields: apps, layout, resource policy, network policy, isolation level |
| Engine creates a profile | planned | profile files are plain JSON, so the existing file-change path applies |
| Isolation boundaries | planned | systemd slices + namespaces for focus; full sandbox for untrusted work |

Focus-mode resource policy and security isolation are separate features and will
be designed separately.

## 9. Isolation

| Piece | Status | Notes |
| --- | --- | --- |
| Extension isolation from the host | done | separate process, socket-only ABI, no privileges |
| Per-environment sandboxing | planned | systemd `Protect*`, namespaces, seccomp profiles |
| Untrusted-code execution | planned | a Builder/Sandbox module, never the shell |

## 10. Live activation and rollback

| Piece | Status | Notes |
| --- | --- | --- |
| Immutable generations + symlink activation | done | `nova-create stage/activate/rollback` |
| Approval before activation | done | interactive prompt; `--yes` only in CI |
| Live reload of a running host | partial | engine writes `reload` to `run/nova/control.sock`; the supervising host is not written yet |
| Automatic rollback after failed health check | planned | engine keeps the previous generation; automatic trigger comes with the supervising host |

## 11. Community extensions

| Piece | Status | Notes |
| --- | --- | --- |
| Manifest + permission manifest | done | `extension.json` |
| ABI versioning | done | `PROTO_VERSION`, engine refuses mismatches |
| Verification before installation | partial | engine builds/tests/runs; signature verification is not wired to extensions yet |
| Publishing format | planned | reuse `.posm` signing and index |

## Near-term order of work

1. Wayland layer-shell backend for `nova-shell` (get the bar on screen under
   sway in QEMU).
2. Resident host with control socket + automatic restart of the extension on
   activation, and automatic rollback on a failed start.
3. Environment profiles (`environments/<id>.json`) and a switcher.
4. Builder module: on-demand toolchains in an isolated directory.
5. Signature verification for extensions, reusing the `.posm` key policy.