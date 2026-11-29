# ADR-0051: The engine reports ready before the GPU device is open

- **Status:** Accepted (product owner, 2026-11-29); to be built under issue #232
- **Date:** 2026-11-29
- **Deciders:** Product owner (issue #232)
- **Supersedes:** none (refines [ADR-0025](0025-engine-launch-and-supervision.md))
- **Architecture refs:** `docs/01-architecture.md` §2 (launch and supervision), §19 (performance budgets); `docs/reference/launch-protocol.md`; issues #232, #224, #143

## Context

The engine's start was thought to be 4.3 s against a 2.5 s budget. Re-measured on this machine it is
2.4–2.8 s, and the profile is unambiguous: opening the GPU device is almost all of it.

Five Gui starts per configuration, release, ready line in ms:

| Configuration | ready (5 runs) | `device_ms` | `compositors_ms` |
|---|---|---|---|
| Vulkan, RTX 3080 (default) | 2426, 2641, 2720, 2806, 3243 | 2356–3016 | 13–21 |
| DX12, RTX 3080 | 2228, 2235, 2424, 4120, 4333 | 1788–4839 | 373–3029 |
| Vulkan, integrated (AMD Radeon) | 2449, 2450, 2668, 2749, 3222 | 2375–3133 | 12–155 |
| DX12, integrated | 2193, 2214, 2215, 2232, 2768 | 1774–2101 | 361–576 |

`request_device` costs 1.8–2.6 s on **every** backend and **both** adapters, so this is not a driver
quirk of the discrete part: the integrated GPU, which is what §19's reference machine is, is just as
slow. Everything else on the path is small — command registry 28–86 ms, preview ring 14–22 ms,
mounts 6–12 ms, server 4–9 ms (the run file is inside that), process load 15–55 ms, and
`caches`, `frames`, `playback`, `project`, `plugins` and `handshake` all 0–11 ms. DX12 trades about
600 ms of device creation for about 360 ms of compositor pipeline creation and lands near 2.2 s,
inside the budget only at the best of five, with a 4.1–4.3 s first run after a backend switch.

So the budget cannot be met while `ready` waits for the device, on any configuration we can measure.
Changing backend or adapter does not earn it.

The reason `ready` waits today is [ADR-0025](0025-engine-launch-and-supervision.md) and #224: a GPU
that cannot be opened must make the engine exit with code 11 inside the supervisor's window, so the
desktop app can tell the person the machine cannot run the renderer rather than hanging.

## Decision drivers

- A 2.5 s budget that no measured machine can meet teaches everyone to ignore the budget.
- The engine is useful before the GPU is: the command surface, the project, the server and agents
  over MCP need no device. Only preview, playback and export do.
- A GPU failure must still be reported. Making start fast by losing the failure path trades a
  visible delay for an invisible hang, which is worse.
- Whatever we do must be measurable, so §19's budget means something afterwards.

## Considered options

1. **Report `ready` before the device is open**, and open it in the background. Start stops being
   dominated by the device; the GPU failure needs a path other than exit 11 during launch, and
   anything that needs the device must wait for it or say why it cannot yet.
2. **Keep waiting, and raise the budget to about 3.5 s.** Honest, no behaviour change, no risk. But
   it accepts a start the person waits through, for work they may not need, and it makes the budget
   describe the implementation rather than the product.
3. **Leave both as they are.** The bench stays over budget and #232 stays open as a known miss.

## Decision

**Option 1** (product owner, 2026-11-29): the engine reports ready before the GPU device is open,
and opens the device in the background.

What that requires, and what this record fixes as the contract:

- `ready` means the server is listening, the command surface is registered and a project can be
  opened — the things that need no device.
- The device opens concurrently. Anything that needs it (preview, playback, render, export) waits
  for it when asked, rather than failing because it is not there yet.
- A GPU that cannot be opened is **still reported**, and no longer by exiting 11 during launch: the
  engine stays up, says so in its state, and the desktop app surfaces it the way it surfaces a
  failed engine today. Exit 11 keeps its meaning for a GPU failure detected before `ready` is
  claimed; the launch protocol must say which failures can still arrive after it.
- §19's engine-start budget then measures what `ready` now means, and the budget stays at 2.5 s.
  A separate figure covers when the device is open, so the device's cost stays visible rather than
  being hidden by the change.

**As built: where the degraded state is readable.** The event `engine.degraded{subsystem, reason}`
tells clients that are already connected. Because a broken machine fails its adapter search in
milliseconds — before the desktop app connects — `rpc.hello` also carries `degraded:
[{subsystem, reason}]`, omitted from the JSON entirely when nothing is degraded, so an older client
sees byte-for-byte what it saw before. That is this decision's "says so in its state" rather than a
new one, and it touches no command, query or MCP tool, so no listed-tool budget moves.

**Decided by:** the product owner, 2026-11-29.

**Pass criteria:** the Gui engine's ready line is comfortably inside 2.5 s on this machine over five
runs, with the device still opening in the background; a command that needs no device answers before
the device is open; a command that needs the device waits for it and then works, rather than failing;
a machine that cannot open a GPU at all still tells the person so, through a path a test exercises,
and never hangs silently; the launch protocol document states what `ready` promises and what may
still fail after it; and a benchmark figure records when the device becomes available, so that cost
is still measured.

## Consequences

**Positive**

- Start is bounded by work the person needs, not by a driver call. Agents over MCP, which never
  touch the device, stop paying for it entirely.
- The device's cost becomes a number of its own rather than a share of a budget it dominates.

**Negative**

- `ready` promises less than it did, and every caller that assumed a device at ready must be found.
  That is the risk in this change, and the reason the pass criteria ask for both sides to be tested.
- The GPU failure path moves from a launch exit code to a running-engine state, which is more code
  on a path that only runs when a machine is broken — exactly the path least likely to be exercised.
  It needs a test that forces it.
- Two figures to watch in §19 instead of one.
