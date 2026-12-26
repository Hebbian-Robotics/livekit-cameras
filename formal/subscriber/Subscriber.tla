--------------------------- MODULE Subscriber ---------------------------
EXTENDS Naturals, FiniteSets

\* One track SID. Registration numbers stand for distinct Arc identities.
CONSTANTS MaxRegistrations, JoinBeforeReplace, GuardPublish, GuardDrop, CancelOnShutdown
Generations == 1..MaxRegistrations
None == 0

VARIABLES newest, live, cancelled, converting, owner, image, closing
vars == <<newest, live, cancelled, converting, owner, image, closing>>

Init ==
    /\ newest = None
    /\ live = {}
    /\ cancelled = {}
    /\ converting = {}
    /\ owner = None
    /\ image = None
    /\ closing = FALSE

\* A replacement first requests cancellation. In the real subscriber the
\* next registration must wait for the previous writer to drop and task to exit.
Register ==
    /\ ~closing
    /\ newest < MaxRegistrations
    /\ IF JoinBeforeReplace THEN live = {} ELSE live = cancelled
    /\ newest' = newest + 1
    /\ live' = live \cup {newest + 1}
    /\ owner' = newest + 1
    /\ image' = None
    /\ UNCHANGED <<cancelled, converting, closing>>

Cancel ==
    /\ ~closing
    /\ newest \in live \ cancelled
    /\ cancelled' = cancelled \cup {newest}
    /\ UNCHANGED <<newest, live, converting, owner, image, closing>>

\* A ready frame can win the select even when cancellation is ready too.
BeginConversion(writer) ==
    /\ writer \in live \ converting
    /\ converting' = converting \cup {writer}
    /\ UNCHANGED <<newest, live, cancelled, owner, image, closing>>

\* A successful conversion attempts one atomic frame-store update.
Publish(writer) ==
    /\ writer \in converting
    /\ converting' = converting \ {writer}
    /\ image' = IF owner = writer \/ (~GuardPublish /\ owner # None)
                THEN writer ELSE image
    /\ UNCHANGED <<newest, live, cancelled, owner, closing>>

\* Stream end can also release a writer without a cancellation request.
Exit(writer) ==
    /\ writer \in live \ converting
    /\ live' = live \ {writer}
    /\ cancelled' = cancelled \ {writer}
    /\ IF owner = writer \/ ~GuardDrop
       THEN /\ owner' = None
            /\ image' = None
       ELSE UNCHANGED <<owner, image>>
    /\ UNCHANGED <<newest, converting, closing>>

Shutdown ==
    /\ ~closing
    /\ closing' = TRUE
    /\ cancelled' = IF CancelOnShutdown THEN live ELSE cancelled
    /\ UNCHANGED <<newest, live, converting, owner, image>>

Next ==
    \/ Register
    \/ Cancel
    \/ Shutdown
    \/ \E writer \in Generations :
        BeginConversion(writer) \/ Publish(writer) \/ Exit(writer)
    \/ /\ closing /\ live = {}
       /\ UNCHANGED vars

\* Assume conversions finish and cancellation eventually wins repeated selects.
Progress ==
    \A writer \in Generations :
        /\ WF_vars(Publish(writer))
        /\ SF_vars(writer \in cancelled /\ Exit(writer))

Spec == Init /\ [][Next]_vars /\ Progress

TypeOK ==
    /\ newest \in 0..MaxRegistrations
    /\ live \subseteq 1..newest
    /\ cancelled \subseteq live
    /\ converting \subseteq live
    /\ owner \in 0..newest
    /\ image \in 0..newest
    /\ closing \in BOOLEAN

SingleReceiver == Cardinality(live) <= 1
RegistrationIntact == owner = (IF newest \in live THEN newest ELSE None)
ImageIsCurrent == image = None \/ image = owner
CancellationDrains == \A writer \in Generations : (writer \in cancelled) ~> (writer \notin live)
ShutdownDrains == closing ~> (live = {} /\ owner = None /\ image = None)
=========================================================================
