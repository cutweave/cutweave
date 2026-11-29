# ADR-0049: The engine applies a client's transport commands in the order they were sent

- **Status:** Accepted (product owner, 2026-11-29); to be built under issue #275
- **Date:** 2026-11-29
- **Deciders:** Product owner (issue #275)
- **Supersedes:** none
- **Architecture refs:** `docs/01-architecture.md` §5.1 (view and transport), §14 (commands), §9 (playback); issues #275, #272

## Context

The editor's transport commands are fire-and-forget: nothing waits for one to answer before the
next is sent, and the engine serves them concurrently. So two keys pressed quickly can take effect
in the wrong order. Found while building WP-2E.04's Shift+Space (#272): pressing End and then
Shift+Space within about 50 ms let the play run before the seek, so playback began from the old
position instead of the end.

It is not specific to those keys. It holds for every transport pair — seek then play, play then
pause, the go-to keys — and it is visible to a person, not only to a test: the flow that found it
now waits for the engine's own playhead rather than assuming the order held.

The transport commands are `view.*` commands registered by the playback subsystem. They are not
journaled and not undoable, and each is cheap; the cost that matters is that a seek may touch the
decoder while a play is starting the audio device.

## Decision drivers

- A person pressing two keys expects the second to happen after the first. Nothing else is
  defensible: a transport that reorders is a transport that cannot be trusted.
- An agent sending a sequence of transport calls should not have to await each one to get the
  order it wrote, and awaiting each one costs a round trip per key on the path that is already too
  slow (#253).
- Ordering must not mean serialising everything: a transport command must not wait behind a long
  document edit, or scrubbing would stall behind an import.
- The guarantee should be stated where a client can read it, not left as an implementation detail
  that a later refactor can quietly drop.

## Considered options

1. **The engine applies each client's transport commands in the order that client sent them.** A
   per-client queue for the transport family: the engine takes the next one only when the previous
   has been applied. Commands from different clients are not ordered against each other, and
   nothing else in the engine is serialised. The guarantee is per client and per family, which is
   exactly what the keyboard needs and what an agent writing a sequence assumes.
2. **The editor awaits each transport command before sending the next.** No engine change, and the
   ordering is obvious in the client. It costs a round trip per key, makes the editor's transport
   path slower in exactly the place #253 is about, and fixes nothing for the CLI, for agents, or
   for any other client that sends two calls quickly.
3. **A sequence number on each transport command**, with the engine refusing or dropping one that
   arrives out of order. It makes the ordering explicit on the wire, but it puts the problem on
   every client, and a dropped command is a worse failure than a late one: the person's key would
   do nothing.
4. **Leave it.** Document that transport commands race and have clients await what they care
   about. Cheapest, and what the flow does today, but it leaves a product defect that a person can
   hit with two fast keystrokes.

## Decision

**Option 1** (product owner, 2026-11-29): the engine applies each client's transport commands in
the order that client sent them. The ordering is per client and confined to the transport family,
so a transport command never waits behind a document edit and clients are not ordered against each
other. Clients keep sending fire-and-forget; the editor's retries and awaits that exist only to
work around the race can go.

**Decided by:** the product owner, 2026-11-29.

**Pass criteria:** a seek immediately followed by a play, sent without awaiting, always plays from
the sought position — tested at the engine with no delay between the two, and at the keyboard with
End then Shift+Space; a transport command sent while a long document edit is in flight is not made
to wait for it; two clients' transport commands are not ordered against each other, and neither can
starve the other; F13's steps no longer need to wait for the engine's playhead to paper over the
race, and the one that does is rewritten to assert the order instead.

## Consequences

**Positive**

- Two fast keystrokes do what they say, for the editor, the CLI and agents alike, with no round
  trip per key.
- The flows can assert the order rather than waiting for a settled playhead, so they test the
  product rather than tolerating it.

**Negative**

- The engine gains a per-client ordering queue for one command family: a place where a slow
  transport command delays that client's next one. A seek that touches a cold decoder will hold the
  play behind it, which is the correct outcome but makes the play's latency the sum of the two.
- The guarantee is per client. An agent and a person pressing keys at the same moment still
  interleave, which is right but must be documented so nobody reads the guarantee as global.
