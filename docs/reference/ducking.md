<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# Auto-ducking (WP-2E.06), as built

A track can be pulled down by the level of other tracks (music under a voice). The settings live
on the track (`Track.ducking`, absent while there are none; `Track.role` says which tracks are
voices) and the mixer reads them through `BusGraph::of_sequence`, so playback, export and the
curve all duck the same way.

Commands: `track.set_role{track, role: none|voice|music|sfx}`, `audio.set_ducking{track, enabled,
sources, threshold_db, reduction_db, attack_ms, release_ms, hold_ms, lookahead_ms, clear}`,
`audio.auto_duck{track}` (sources: every other audio track with the voice role; every number the
default), `audio.get_duck_curve{track, from, to}`. All are catalog tools. Event: `playback.meters`
`buses[].gr_db` (positive dB of reduction, 0: none).

## No `audio.set` variant (decided)

The plan once listed an `audio.set` (`audio_set`, core) variant `ducking`. It is not built, by decision (issue #312), and the WBS row is corrected:
`audio.set` is addressed to clips (`item`/`items`) and ducking belongs to a track, so a variant
would need a second addressing mode in a core tool and spend core MCP budget. `track.set_role` and
`audio.set_ducking` (both catalog) cover the same surface.

## What it does, in numbers (defaults)

* The detector is the mean square of the summed source buses after their fader (10 ms one-pole),
  compared with `threshold_db` (-35 dB RMS: a sine at -32 dBFS peak). Above it the track is
  pulled down by the whole `reduction_db` (-12 dB); it is a gate, not a compressor.
* **Attack:** the whole 12 dB in 50 ms (0.24 dB/ms), starting 10 ms before the voice (lookahead).
  Measured: -12.0 dB 38.5 ms after a voice at -18 dBFS starts, with the follower's 0.5 ms on top.
* **Hold:** 100 ms after the follower falls under the threshold, which itself takes about 32 ms.
* **Release:** the whole 12 dB in 400 ms (0.03 dB/ms). Measured: within 0.5 dB of 0 dB 505 ms
  after the voice ends.
* **A gap between two phrases.** A gap shorter than about 130 ms leaves the music fully down. A
  gap of 400 ms lets it rise about 8 dB (from -12 to -4 dB) before the next phrase pulls it down
  again at the attack slope. A gap of 2 s or more lets it come all the way back.
* Silent, off or sub-threshold sources change no sample (bit for bit).

## The real-time path

Everything is allocated when the plan is built (`Control::build`); the callback allocates and
locks nothing. A plan that changes the settings adopts the running state, so changes are
continuous: the ramp keeps its position and only its target or slope moves. A new lookahead moves
the gain tap one frame per eight; switching a ducker off releases at the release slope.

**Latency.** With no ducker in use `latency()` is the limiter's alone (245 frames at 48 kHz). With
one it is 960 frames (20 ms) more, because every bus is delayed so the gain can look ahead.
Switching ducking on or off while playing glides that delay at 1/32 frame per frame with linear
interpolation (a 3 % pitch drop for 0.64 s, no step) and the mixer's position follows it; a seek
starts at the delay its plan calls for. A cleared ducker stays in the plan, off, until the next
seek, so its reduction releases instead of stepping. The audio clock reports the heard timeline,
so a voiceover take anchored to it stays on the timeline; during the 0.64 s glide the clock runs
3 % slow. Measured on the real-time mixer: a click at a known timeline sample is where the reported
position says it is, exactly before and after the glide and within 7 frames (0.15 ms) during it;
takes started before and in the middle of a glide, with ducking switched on and off while they
recorded, anchored between the clock's own readings taken either side of the anchor.

Preview and export run the same stage and agree to the bit (the test renders the real-time mixer
at 256, 480 and 1000-frame buffers against the offline mix: largest difference 0).
