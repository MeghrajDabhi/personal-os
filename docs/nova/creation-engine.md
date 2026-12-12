# NOVA Creation Engine

This document describes what is implemented today, how it works, and what is
still missing. It is deliberately short on claims and long on mechanisms.

## What exists

| Component | Path | Language | Status |
| --- | --- | --- | --- |
| Extension ABI (v1) | `crates/nova-proto` | Rust | implemented, unit-tested |
| Extension SDK | `crates/nova-sdk` | Rust | implemented |
| Host runtime (headless backend) | `crates/nova-shell` | Rust | implemented, e2e-tested |
| Floating taskbar extension | `extensions/floating-taskbar` | Rust | implemented, unit + e2e-tested |
| Creation engine CLI | `crates/nova-create` | Rust | implemented, e2e-tested |
| Headless execution harness | `crates/nova-shell/src/headless.rs` | Rust | implemented |

## Why an extension ABI and not a config key

The requested feature — an animated, auto-hiding floating taskbar — did not
exist in the repository. There was no compositor, no shell, no panel and no
extension interface. The first deliverable is therefore the interface plus a
real implementation of the feature:

```
user request
  -> nova-create inspect     (reads ABI + existing sources)
  -> nova-create plan        (structured plan, permissions, risks)
  -> cargo build             (isolated target dir under --root)
  -> cargo test              (the extension's own tests)
  -> nova-shell headless     (the real binary runs, real frames)
  -> nova-create stage       (immutable generation + source snapshot + logs)
  -> approval                (interactive, or --yes in CI)
  -> nova-create activate    (symlink flip, live reload if a host listens)
  -> nova-create rollback    (flip back to the previous generation)
```

## The ABI

Extensions are **separate processes**. The host passes a Unix socket path in
`NOVA_SOCKET`; the host sends `Hello`, `Status`, `Input` and `Frame` messages and
receives RGBA frames plus a small action list. There is no `dlopen`, no shared
memory, no compositor file descriptor and no privilege.

This means:

* an extension cannot crash the host;
* an extension can be rendered into an offscreen buffer, so it is testable
  without a display server;
* generated code can only produce pixels and named actions, never syscalls.

The host filters `SystemStatus` through the manifest permissions and validates
every action. `Launch` is accepted only for a command in the declared launcher
set; `SetVolume` only with the volume permission and in range.

## What the taskbar implements

* Floating bar, 720x64, rounded glass body, soft shadow, centred 12 px above the
  bottom edge.
* Reveal on the bottom hot strip or keyboard focus; 220 ms cubic ease-out
  entrance, 180 ms ease-in exit; 2.5 s idle timeout; hides after the pointer
  leaves.
* Six launchers with hover and keyboard focus, running-application dots,
  left/right/tab focus movement with wrap-around, Enter to launch, Escape to
  hide.
* Wi-Fi signal bars, volume bars with a `SetVolume` action, battery level with
  colour thresholds and a charging marker, and a bitmap clock.
* Its own software rasteriser (SDF rounded rectangles, circles, bitmap font) in
  premultiplied RGBA, which is what `wl_shm` expects.

## Evidence produced by CI

`tests/nova/e2e.sh` runs the whole lifecycle in an isolated root and fails if any
step is untrue. The uploaded artifact contains:

* `inspect.json`, `plan.json`, `apply-1.json`, `apply-2.json`, `state.json`;
* `summary-1.json`: per-frame alpha energy, top row and pixel hashes;
* `frames/frame_*.ppm`: real rendered frames from the extension process;
* build/test/smoke logs from the engine.

`assert_headless.py` checks the frames, not the source: invisible first, reveal
within the expected frame window, monotonic entrance, settled position, retained
while in use, hidden at the end, exactly one accepted launch and one accepted
volume change.

## What is not done yet

* **Wayland backend.** The host renders headlessly. The layer-shell backend for
  sway/wlroots is designed but not implemented, so the bar does not yet appear
  on a real desktop session.
* **Live reload supervision.** Activation flips the symlink and sends `reload`
  to a control socket; the resident host that consumes it is not written yet.
  The e2e test proves activation by re-running the host against the new
  generation.
* **AI-generated source.** The engine's generation stage currently takes a
  source tree that was authored as part of this milestone. Wiring an LLM that
  emits that tree is a separate, smaller step than the build/test/activate
  pipeline it feeds.
* **Desktop integration.** Running applications, real Wi-Fi/volume/battery
  events, and application launching are represented by the host's status data;
  on a live desktop they will be fed by the compositor and the audio service.
* **Boot screens, environments, isolation.** Not started; see
  `docs/nova/architecture.md` for the planned subsystems.

## Security model

* extensions run as the invoking user, never root;
* no filesystem, exec or compositor access through the ABI;
* permissions are declared in `extension.json` and enforced by the host;
* every generation keeps its source snapshot and logs;
* activation is a symlink flip; rollback is a second flip;
* the engine refuses manifests with a mismatched id, ABI or entry point, and
  refuses to activate a generation that is missing from disk.