# Check receiver replacement with TLC

Can a receiver that is still preparing a frame corrupt the next receiver's
snapshot? The subscriber waits for the previous task to exit. The store also
checks the writer's identity under the same lock as each mutation. This model
lets you disable each protection independently.

## Run the checks

Use Java 21, Bash, ripgrep and the
[TLA+ tools 1.8.0 release](https://github.com/tlaplus/tlaplus/releases/tag/v1.8.0).
From the repository root on Linux, run

```sh
export TLA2TOOLS="$HOME/.cache/tlaplus/v1.8.0/tla2tools.jar"
mkdir -p "$(dirname "$TLA2TOOLS")"
curl -fLsS https://github.com/tlaplus/tlaplus/releases/download/v1.8.0/tla2tools.jar -o "$TLA2TOOLS"
echo "9b36e67cd0e1200c7c9cb7cb33ee3b23ace9df55d15e90a9a939f04a5a771ea1  $TLA2TOOLS" | sha256sum -c -
formal/subscriber/check.sh
```

The [check script](check.sh) defines each scenario and its expected result.
It prints state counts for successful runs and action traces for deliberate
regressions. A regression must violate the specified property to pass.

For example, TLC found this sequence when the publish guard and join were
disabled. Receiver 1 registers, receives cancellation, then receiver 2 registers.
Receiver 1 wins a ready frame in the cancellation race and publishes it into
receiver 2's slot. A single replacement is enough. Keeping the publish guard
prevents this write even when both tasks remain live.

## How the model corresponds to Rust

- [Subscriber](../../native/frames/src/subscriber.rs) is modeled for one SID.
  `Cancel` covers unsubscription and the first step of replacement. `Register`
  waits for the old receiver to exit when `JoinBeforeReplace` is enabled.
- [Receiver](../../native/frames/src/receiver.rs) prepares one decoded frame
  at a time. `BeginConversion` and `Publish` let cancellation interleave with
  preparation and publication of the deferred image. `Exit` includes dropping
  the writer. `Shutdown` combines session and receiver cancellation signals.
- [Frame store](../../native/camera-frame-store/src/lib.rs) compares allocation
  identity. The model uses a fresh number per registration and zero for absence.
  `newest` records registration history independently of the store's `owner`,
  so deleting a replacement can be detected even if no image has arrived.
  The model ends at publication. A reader can still be encoding a JPEG when
  the receiver exits. The store checks registration identity again before
  caching the result. Rust tests cover this separate race.

Increase `MaxRegistrations` in [Subscriber.cfg](Subscriber.cfg) to explore more
replacements of one SID. Frame cycles can repeat indefinitely.
The store stress cases allow a cancelled writer
to keep attempting publications until exit, even though Rust exits on
`Superseded`.

The progress checks assume frame preparation eventually finishes and cancellation
eventually wins if the receiver keeps returning to the select. They check that
cancelled tasks exit and shutdown empties the store. They give no time bound.
TLC checks [the model](Subscriber.tla). It cannot establish that the Rust
implementation follows the model. Cross-room SID collisions, manual producers,
publication recovery, SDK event ordering and room closure are outside its scope.

## Cancellation during stall recovery

[Recovery.tla](Recovery.tla) follows one publication across two subscriptions.
The model assumes the SDK can enable a fresh track before the application
handles queued room events. Clones of the publication refer to its current track.
Joining the previous receiver before starting its replacement therefore
protects the frame store but cannot prevent this sequence.

1. The previous receiver starts collecting stall diagnostics.
2. The SDK detaches the first track and attaches an enabled replacement.
3. The previous receiver pauses the publication. This disables the replacement.
4. Cancellation interrupts the restart delay and the previous receiver exits.
5. The new receiver sees a paused publication and skips stall recovery.

With `RestoreOnCancel = FALSE`, TLC finds a violation of
`ReadyReceiverEnabled`. Checking progress separately shows that the replacement
can remain disabled forever. Restoring delivery on both exits from the delay
passes the safety, recovery and shutdown checks. The
[live-room check](../../native/frames/README.md#live-room-integration-check)
exercises cancellation with the actual SDK.

The [configuration](Recovery.cfg) assumes queued events, diagnostics, timers
and cancellation eventually run. No other component changes enablement.
`DeliveryRestored` checks the local enabled flag until detach or shutdown.
Network delivery, publisher muting and frame decoding are outside this model.
