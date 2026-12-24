# Engineering rules

Tangent is a deterministic state machine around Chromium. Facts have owners,
transitions are atomic, effects are verified, and projections are disposable.

One rule covers the rest:

> Every fact has exactly one authority. Every change reaches that authority
> through exactly one gateway. Everything else is a projection or a checked
> effect.

This does not mean one global state object. It means one owner for each fact.

| Fact | Authority |
| --- | --- |
| Live tab membership, order, active tab, split membership | Chromium's `TabStripModel`, in the host that owns the tab |
| Saved tabs, folders and favorites | Chromium's `BookmarkModel` |
| Space and profile bindings, what each window shows | `WorkspaceState` |
| Which native view a page is attached to | `TransplantController`, as a checked effect |
| What the interface draws | None. It is a projection |

[The tab model](tab-model.md) has the details. Comments in the code cite these
rules by number, so the numbers do not change.

## The rules

### 1. One fact, one owner

Every fact has one authoritative representation. Others may be caches, indices
or projections, never peers that have to be reconciled. If two structures can
disagree about a fact, delete one or redefine what it owns.

### 2. One write path

A fact has many readers and one mutation gateway. The interface, extensions,
restore, sync, keyboard commands and automation all enter through it. A second
path that makes the same change is a defect even while it works.

### 3. Transitions, not setters

Model an operation as one transition that owns its validation, effects, commit,
publication and failure behaviour. Callers express intent. They do not move a
tab, edit a bookmark, flip a bit and refresh the interface in sequence.

### 4. Validate, effect, verify, commit

A transition that crosses a boundary has one shape:

    validate → prepare → effect → verify → commit → publish

Logical state is committed only after the effect is observable. A function that
returned, or a pointer that is not null, is not evidence. No effect happens
before the request is validated.

### 5. No best effort

An operation ends in the complete new state or the complete previous state. If
a true rollback is impossible, it ends in an explicit fail-closed state, such as
a window on its landing page with its claims released. It never reports failure
and leaves part of its work behind.

### 6. Projections are pure and disposable

Interface state, extension objects, sidebar rows and caches are computed from
authorities. They never repair an authority or feed one, and can be thrown away
and rebuilt without losing information.

### 7. Never infer across domains

A fact in one authority cannot be guessed from a nearby fact in another. A host
with tabs does not mean this window displays one. A host's active tab is not
necessarily the tab a window shows. A bookmark under Favorites does not prove
that its live page is in the favorites host. Ask the owner.

These pairs look alike and can diverge:

| Facts that diverge | How to make them differ | What must hold |
| --- | --- | --- |
| Tab owner and current presenter | Show one space in two windows, one with a split | Only the pane that asked receives its sheet. Hidden hosts stay hidden. |
| Focus and command target | Activate a sibling in the second window before the first opens a split | Both members are explicit. The second window keeps its page. |
| Requested and displayed frames | Enter and leave HTML fullscreen twice, then scroll | DOM and submitted frame offsets both advance. |
| Session IDs and extension IDs | Listen for navigation and requests before and after a space move | Event filters and tab lookups agree. The permission key stays the original session ID. |
| One player and its tab | Mute a sibling video while the first is in Picture in Picture | The button follows its own video. Tab audio stays on. |
| Gesture distance and window displacement | Move across displays, or clamp at an edge | The final frame is used. A pointer moved on its own is left alone. |
| Host-active tab and presented tab | Open a tab dialog, then switch to another space | The dialog hides on detach and never appears over another tab. |

Types carry the distinction. `PresentationTarget` is resolved from the attached
page and is used for interface work. `PhysicalTabOwner` is used for model
access. `NavigationTarget::Resolve` is the only thing that chooses a committed
destination. `SplitParticipants::Commit` takes both pages and resolves their
indices together. These results live for one task and are not stored.

`tools/clang/contracts.py` checks the resolved calls against the reviewed list
in `tools/clang/contracts.txt`. A new entry there needs a reason and a test that
makes the two facts differ. Approvals are never regenerated automatically.

When a defect comes from a false equivalence, name the two facts, look for every
other use of the same shortcut, including the Chromium patches, and add a test
that forces them apart and checks both the intended effect and the participant
that should not change.

### 8. Effects carry receipts

Attaching a view, loading a profile, creating a host and moving a tab are
effects. They return enough evidence to verify what happened: which contents,
under which parent, in which pane. A boolean cannot prove identity or
placement. Verify after the last external writer. Chromium, for example, can
reparent a dialog between its construction and its display.

### 9. Identity is a law, not metadata

A durable ID has enforced cardinality: within a profile, one tab ID has at most
one live `WebContents`. Every boundary that creates, restores, moves, discards
or adopts a tab enforces it. Before creating a page because the expected host
lacks it, check whether another host has it.

### 10. Async work is an explicit state machine

No sets of booleans whose combinations imply a lifecycle:

    NotStarted → InFlight → Completed
                        ↘ Failed (retryable)

Every callback carries a generation, and a stale completion does nothing.
Waiters join the operation in flight instead of starting another.

### 11. Observers report facts

An observer captures what happened and enqueues one serialised transition. It
does not repair, infer global state, write to another authority or depend on
the order observers run in. The system stays correct when notifications are
duplicated, merged or late: they affect freshness, not truth.

### 12. External input is hostile

Session files, bookmark sync, extensions, renderer callbacks, native window
teardown and stale files are untrusted input to the state machine. Validate
identity, ownership, lifecycle and bounds first. Sync and extensions are
first-class writers of Chromium's models: turn their changes into the same
Tangent transaction, reject them, or reconcile them deterministically before
anything is published.

### 13. Programmer errors crash, environmental failures recover

`CHECK` is for states that cannot occur. A missing profile, a damaged file, a
failed native attachment or a window that disappeared is an ordinary error with
a designed outcome. A `CHECK` is never a rollback strategy.

### 14. Bound all work

Every queue, traversal, retry, recursion and fan-out has a bound or a coalescing
rule. No work grows as events × windows × tabs × saved rows. Prefer one dirty
bit and one complete projection to a projection per event.

### 15. Keep the core boring

The authority layer is small, deterministic and as free of the browser as
possible. Adapters translate. They do not invent policy.

### 16. No raw escape hatches

Raw access to a physical `Browser`, `TabStripModel`, `WindowController`,
bookmark node or native view stays inside the adapter that owns it. An adapter
classifies each operation: page operations may delegate to the `WebContents`,
ordering goes through the host-aware gateway, work across windows or hosts is a
Tangent transaction, and anything else fails explicitly.

### 17. Prevent rather than reconcile

Prevent the second writer, the duplicate identity and the illegal move. Do not
allow divergence and then build machinery to converge it. Reconciliation is for
remote systems.

### 18. Every abstraction deletes a failure mode

An abstraction earns its place by removing a write path, making an invalid state
unrepresentable, centralising a transition, enforcing an invariant or deleting
duplicated logic.

### 19. A boundary carries facts, never conclusions

A value that crosses a process, language or push boundary and is a function of
other values crossing the same boundary is a cache, and nobody will maintain its
invalidation. Send the inputs and derive at the consumer. The test is
mechanical: if the receiver could compute the value from what it already
receives, it must.

This decides where product logic lives. C++ talks to Chromium: which tabs exist,
what a bookmark tree contains, which identity a page carries. Which section of
the sidebar a row belongs to is decided in Rust, next to the gesture that has to
satisfy the rule and the fast tests that cover it.

Two things stay in C++: validity assertions about its own authorities, and the
order of transactions.

## Three laws

**Identity scope is explicit and enforced at ingress.** Every durable ID
declares its scope, and every entry point enforces it. A profile-scoped ID is
never compared process-wide. A process-wide ID has its duplicates rejected
where they enter.

**No observer sees a transaction before it commits.** A transaction that changes
a model others watch holds its events for its whole extent. A failed transaction
emits nothing, not a create followed by a remove.

**Rollback replays an exact receipt.** A forward effect returns the precise prior
state: indices, selections, parents, active panes. Rollback restores from it.
Calling the opposite command appends where the original was inserted and loses
the selection.

## Reviewing a change

A change to stateful code answers these in its description:

- Which facts change, and who owns each?
- What is the only way to change them, and who else can write to them?
- What proves each effect, and what is the rollback or fail-closed state?
- What is created, and who retires it?
- What happens with two windows?
- What happens if it is interrupted after each effect?
- Which test makes the right target differ from a plausible wrong one?

Tests run at the production boundary, not only against fakes. The standing
scenarios are: two windows showing one space with different tabs; an effect
requested through a hidden tab owner; a bookmark changed while its tab is live;
an extension that duplicates or moves a favorite; a failure after a host was
created or a tab was moved; a native attachment that is stolen or missing;
profile or window destruction at each asynchronous stage; and a duplicate
durable identity. After each operation the assertion is the same: for every live
tab, saved binding, window claim, host membership and native attachment, all
authorities and checked effects agree.
