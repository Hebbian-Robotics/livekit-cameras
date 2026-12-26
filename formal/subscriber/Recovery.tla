----------------------------- MODULE Recovery -----------------------------
EXTENDS Naturals

\* One publication, two successive video tracks, one joined receiver at a time.
CONSTANT RestoreOnCancel
VARIABLES newest, attached, enabled, receiver, phase, cancelled, closing
vars == <<newest, attached, enabled, receiver, phase, cancelled, closing>>

Init ==
    /\ newest = 1 /\ attached = TRUE /\ enabled = TRUE
    /\ receiver = 1 /\ phase = "reading"
    /\ cancelled = FALSE /\ closing = FALSE

\* SDK callbacks queue room events. The current publication can change while
\* the previous receiver still holds a clone and awaits its stall report.
Detach ==
    /\ ~closing /\ attached
    /\ attached' = FALSE /\ enabled' = FALSE
    /\ UNCHANGED <<newest, receiver, phase, cancelled, closing>>

Attach ==
    /\ ~closing /\ ~attached /\ newest = 1
    /\ newest' = 2 /\ attached' = TRUE /\ enabled' = TRUE
    /\ UNCHANGED <<receiver, phase, cancelled, closing>>

Cancel ==
    /\ ~closing /\ ~cancelled /\ receiver # 0
    /\ (~attached \/ receiver # newest)
    /\ cancelled' = TRUE
    /\ UNCHANGED <<newest, attached, enabled, receiver, phase, closing>>

Start ==
    /\ ~closing /\ attached /\ receiver = 0
    /\ receiver' = newest /\ phase' = "reading"
    /\ UNCHANGED <<newest, attached, enabled, cancelled, closing>>

Stall ==
    /\ phase = "reading" /\ enabled /\ ~cancelled
    /\ phase' = "reporting"
    /\ UNCHANGED <<newest, attached, enabled, receiver, cancelled, closing>>

\* set_enabled(false) targets the track currently held by the publication.
Disable ==
    /\ phase = "reporting" /\ enabled
    /\ enabled' = FALSE /\ phase' = "delay"
    /\ UNCHANGED <<newest, attached, receiver, cancelled, closing>>

Timer ==
    /\ phase = "delay"
    /\ enabled' = attached /\ phase' = "reading"
    /\ UNCHANGED <<newest, attached, receiver, cancelled, closing>>

Stop ==
    /\ cancelled /\ receiver # 0
    /\ enabled' = IF RestoreOnCancel /\ phase = "delay" THEN attached ELSE enabled
    /\ receiver' = 0 /\ phase' = "idle" /\ cancelled' = FALSE
    /\ UNCHANGED <<newest, attached, closing>>

Shutdown ==
    /\ ~closing /\ closing' = TRUE
    /\ cancelled' = (receiver # 0)
    /\ UNCHANGED <<newest, attached, enabled, receiver, phase>>

Next ==
    \/ Detach \/ Attach \/ Cancel \/ Start \/ Stall \/ Disable \/ Timer \/ Stop
    \/ Shutdown
    \/ UNCHANGED vars

\* Assume queued events, diagnostics, timers and cancellation get processed.
Spec == Init /\ [][Next]_vars
             /\ WF_vars(Cancel) /\ WF_vars(Start) /\ WF_vars(Stop)
             /\ WF_vars(Disable) /\ WF_vars(Timer)

TypeOK ==
    /\ newest \in 1..2 /\ receiver \in 0..newest
    /\ phase \in {"idle", "reading", "reporting", "delay"}
    /\ (receiver = 0) = (phase = "idle")
    /\ attached \in BOOLEAN /\ enabled \in BOOLEAN
    /\ cancelled \in BOOLEAN /\ closing \in BOOLEAN
    /\ (enabled => attached)

ReadyReceiverEnabled ==
    (attached /\ receiver = newest /\ phase = "reading" /\ ~closing) => enabled

DeliveryRestored ==
    (attached /\ ~enabled) ~> (enabled \/ ~attached \/ closing)

ShutdownDrains == closing ~> (receiver = 0)
============================================================================
