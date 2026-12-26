# Skydive for Linux: design

The helper is a Linux client of the server macOS Skydive talks to
(`POST https://chatgpt.com/realtime/sd`, WebRTC, JSON events on a data
channel). It does what macOS Skydive 26.1213.1002518 does, in macOS's
words. It differs only where Linux forces it to: portals and compositors,
global shortcuts, the seat's one pointer (which the model moves, so its
motion and the hand-off between the model and the user are Linux's own),
and the server's `windows` keyboard profile (Ctrl shortcuts, a `win` key)
with a context line that says the desktop is Linux.

## Owners

Four owners, and nothing shared between them but channels.

| Owner | Thread | Owns |
|---|---|---|
| surfaces (`ui`) | main, GPUI | windows, views, the text being typed, every animation's clock |
| core (`core`) | one, tokio current-thread | `State`, `Settings`, the `Session`, the bus, both sockets |
| hands (`hands`) | one per session, calloop | input devices, the pointer's place, the witnesses of the user's hand, glides and waits |
| media (`media`) | GStreamer's | the pipeline; posts `MediaEvent`s to core |

Core publishes an `Arc<Snapshot>` on a watch channel; the surfaces draw
it and send `UiAction`s. A snapshot changes only when something happens:
what moves by the clock (a glide, a countdown, a fade) is in it as the
times it runs between, and the views draw it frame by frame. Each surface
is told only of its own part. The session sends `ToHands` and gets `FromHands`.
Who has the devices is the session's `takeover::Arbiter`: the hands report
what they see of the user, the arbiter decides, and the session carries the
decision out as the hands' mode and the executor's gate
(`docs/takeover.md`).

## Data flow of a command

```
data channel ─▶ wire::Incoming::decode ─▶ session::executor
   computer.commands        strict; malformed = protocol error
      batch_seq check (starts at 1, +1)
      begin/delta  ─▶ ink previews; computer.text typed as its deltas come
      ready        ─▶ wire::Command::decode(picture, clock)   invalid → failed/invalid_command (+client.error)
                   ─▶ stale check (display fence, no picture, planned before the user's input) → skipped/stale_context
                   ─▶ control gate (the user has control: held ≤ 4 s; paused: interrupted/user_input)
                   ─▶ review gate  (a review running or pending refuses other commands)
                   ─▶ route: ink engine │ inspect │ hands │ stop/hangup (ends the session)
results ◀─ one `computer.command.results` per command, at its end, with held_modifiers (`[]` too)
```

Statuses and codes are `wire::Outcome`: nothing else can be sent.
`succeeded` carries the start time on the session clock (`clock::Seconds`,
monotonic seconds since the helper started, CLOCK_MONOTONIC); an
inspection's is its start.

## Modules

```
main.rs              CLI verbs; clock::start(); seat; core thread; ui::run
clock.rs             session clock (seconds), NTP/Unix conversions
picture.rs           macOS picture/inspect sizes (edge 1024, 768/2048 tiles), text size, picture ↔ points
config.rs            paths, Settings, the settings page (sections/controls) and its changes
sockets.rs           the control socket and ChatGPT's settings socket, as wire protocols
core.rs              the event loop: requests, UI actions, shortcuts, session events
state.rs             State, Snapshot, Phase; the pill's words, tone, slots and bar; the halo
issue.rs             ComposerIssue: macOS's titles, details, buttons
takeover.rs          who has the devices: the arbiter (Model, Suspect, User, Returning, Paused)
desktop/             survey, plan, portal, outputs, describe (context), shortcuts, lock, exclude
input/               trait Input (output points), ei, wlr, typing, keymap
hands/               physical execution: moves, clicks, keys, text, scroll, review;
  witness.rs         the cursor and seat witnesses of the user's hand; idle.rs the idle notifier
ink/                 the ink engine: decode, per-tool state, playback, canvas, drawings
memory/              the server's memory: records, the store (state file + journal,
                     attachments), the snapshot a session offers and its restore pages,
                     the exchange
server/              the server: Service (the seam the desktop test answers), auth (codex
                     app-server credentials), transport (offer, POST realtime/sd, error classes,
                     tbo/primary), wire (every data channel event, both ways)
media/               pipeline, webrtcbin, encoders, voice sender, data channel;
                     capture (picture scaling, inspect frames, capture stamps), sei, abs_capture_time
session/
  mod.rs             Session: start steps, held start, running, ending, resume; owns media, hands, executor, arbiter
  turn.rs            the model's turn from the server's tasks (`memory.update`)
  executor.rs        command lifecycle: batches, fence, gate, inspect, streamed text, results
  link.rs, debug.rs, record.rs   debug panel figures, command words, recordings
ui/                  shell (layer-shell | X11: windows and their places), pill (glass,
                     size, buttons), composer, status, overlay, debug (the panel)
x11.rs               the X11 windows' needs without layer-shell: click-through, above, placement
bin/                 skydive-desktop-test (--features desktop-test): the desktop tests, tests/README.md
```

## Rules by area

**Picture.** `picture::Picture::of(Display{pixels, points})`. The capture
scales to `size`; the model's coordinates are picture pixels; the hands
and overlay get display points (`to_points`). On a display change the
executor raises the fence: until the first frame of the new size is sent,
commands are `skipped/stale_context` and a pending inspection
`failed/stale_context`. The picture size and the context follow the
display; nothing tells the model.

**Inspect.** One at a time (`skipped/inspection_pending`), none without an
inspect size (`skipped/no_more_detail`). Media sends frames at the inspect
size on the same track; `computer.inspect.started` for a frame captured at
or after the picture the model asked on ends it `succeeded` (timestamp =
start). The capture branch drops upstream RECONFIGURE at its pacer: a new
picture or inspect size is the scaler's, and a renegotiated PipeWire stream
loses the last frame its keepalive repeats for a still screen;
3 s without it is `failed/inspection_timeout`; the turn's end
`failed/turn_ended`.

**Hands.** Input in display points of the shared output. The pointer the
user sees is the real one (one per seat): the hands move it, and the
overlay draws its halo from the same `hands::Glide` (from, to, start,
duration), so the two cannot part. A move takes `base + k·log2(1 + d/40)`
(Balanced 120 + 65 ms, at most 550; Deliberate 180 + 100, at most 900; Fast
70 + 35, at most 300; never instant) on the minimum-jerk curve, each 8 ms
step where the clock says. From a place nobody knows it starts where the
hands left the pointer. A freeze holds it and shifts its clock; the overlay
is told the still point and the shifted glide. A button waits `SETTLE` 90
ms after the last landing; keys wait 120 ms after a click. Click = 32 ms
press at the pointer; `computer.press` holds its keys 32 ms too. Scroll:
wheel pixels as logical pixels, unscaled, spread over 90–320 ms on the
same curve, then `axis_stop`/`scroll_stop`. Text: runs of 12 characters,
the loop served between runs, so a takeover or a stop cuts it within a
run; 0.25 ms per key event (4 ms on libei). Validation at run: held key,
held button, release before text/confirm. Every use of the devices is
stamped before and after the call, so the seat witness never takes the
hands' own input for the user's. Review: glide to the target, count down;
the confirm ends `succeeded` with `output.review` elapsed/continued, or
`interrupted/review_cancelled`. Dropping `Hands` closes their channel and
does not wait: the thread lets go of what it holds on its way out.

**Streamed text.** As macOS's: a `computer.text` whose `begin` comes while
it could run (nothing running or queued, no review or safety check, the
keys not held from the model, not stale) starts at once, and each
`delta{field:"text"}` is typed as it arrives. `ready` brings the whole
text: it must begin with what was typed (else "Invalid typing delta.", a
protocol error), the rest is typed, and the result goes when the hands are
done. A `begin` that cannot run then waits for `ready` and is typed whole.
While a text streams, another command's `begin` or `ready` is a protocol
error ("Command before typing completed.", "Overlapping typing command."),
as macOS's typing errors are. The user's hand cuts the text: nothing more
is typed and `ready` answers `interrupted/user_input`; `cancelled` before
`ready` drops it with no result.

**Video.** H.264 Baseline at a steady 30 frames a second, as macOS's
(fewer only where the monitor runs slower): a frame is sent on damage, at
most one a frame time, and the last one again when none came for a frame
time, so a still screen keeps the rate. The bitrate starts at macOS's cap
for the picture (`max(4·W·H, 500000)`: 2621 kbit/s at 1024×640) and the
loss-based estimate lowers it (NVENC, VA-API; the software encoders keep
it). An IDR starts the stream and every new size; the server's PLI/FIR asks
for more. The display fence and the inspection end on the first frame of
the new size, which the cadence brings within a frame time.

**The user's hand.** `docs/takeover.md`. The witnesses report, the arbiter
decides: an off-trail cursor sample freezes the hands until a second sample
or the seat confirms it (else it is dismissed), seat input is believed at
once. A takeover cuts the running command once (`interrupted/user_input`),
skips the queue (`skipped/stale_context`) and holds what comes until control
returns by itself (1 s still, then a 2.5 s countdown) or the user hands it
back; a takeover of 20 s becomes a pause that says so. Seat input that a
Skydive shortcut or a click on Skydive explains is excused. Pause answers
everything `interrupted/user_input` at once. A review is frozen by the
hand, not cancelled.

**Turn.** A turn is the server's task, not a guess from quiet:
`session::turn::Turn` reads `memory.update` (also with no memory kept,
from whole edits). It begins with the request and lasts while a task is
`active`; `done`/`success` (or the model's `computer.stop`) ends it as
done, any other end of the last active task otherwise; an
`assistant_text` with no task ends a question. Where the server has told
of no task in the session, a command batch starts the turn. A pause that
cut the work holds the turn until Continue task, a request or Stop.
`Phase::Working` is the turn or the devices still busy; the model is thinking while the turn is
on, nothing runs, and its last item is not `assistant_text`. The title is
the newest active task's (or `computer.label.updated`).

**Ink.** `computer.ink` decoded and validated as macOS's translator and
parser do; per-tool state (colour, size, speed, position, gesture) for
pen..pen7, bg, eraser, selection, text1; relative points; answered
`succeeded` at once, played per tool in order, tools in parallel; one
preview at a time. Errors are `failed/invalid_command` only.

**Audio.** The mic is only sent in voice: the sender is inactive (no RTP)
until the first mic buffer. Stopping voice, muting, focusing the composer
and stopping the session drop pending mic audio and send the literal
`{"type":"audio_clear"}`. Downlink audio is never played.

**Transport.** The macOS offer (with `platform: "windows"`), `dot_id` from
`tbo/primary` (asked once a run, in the background; the offer never waits
for it), deadlines ICE 8 s, HTTP 20 s, channel open 8 s,
`session.created` 20 s; 201 is the only success; errors classed by
`error.code`; 401 refreshes the credentials and retries once; redirects
refused; no `Accept-Language`.

**Held start** (macOS's instant connect). When the composer opens, and
0.35 s after a session ends while it is still open, core starts a session
held in the background (`core::Standby`): it shares the screen only with a
stored restore token (never a portal dialog), starts the hands, posts the
offer and keeps the 201 answer without applying it. The user's request
takes it up (`Session::consume`): the kept answer is applied at once and
the channel opens within 5 s, or the session falls back to a regular offer
on the same screen share. A kept answer older than 30 s, or one whose
memory snapshot is behind the store (an edit, or another session since),
is not used: a regular offer. The held session is dropped without a word
when the composer closes, on lock, sleep or quit, when the portal owner
changes, when the settings change and when it fails. There is no signal for
a change of the ChatGPT account on Linux (asking the app server costs a
process), so a request within the 30 s runs on the account the held start
asked for; the limit bounds that window. The reuse is of a pending peer
connection: the answer is applied to the same webrtcbin that made the
offer, so its DTLS certificate is the one the answer names. No
`robots.txt` probe: the offer's own answer tells reachability.

**Memory.** `memory::Conversation` over `memory::store::Store`, one
directory per account under `$XDG_STATE_HOME/codex-skydive-linux/memory/`.
Every session offers `history` (a new numbered history session, or the
same one with `resume` and `last_item_sequence`) and a `state_snapshot` as
macOS's: the ten visible tasks that came up last (the latest of `created`,
`changed`, `activated` and `deactivated`; not `last_accessed`, not the id)
and every open one, with their files and the shared ones. The server checks
it once the pages come: a task left out that came up later than one of the
ten is "Invalid session stream." and the end of the session. The other
tasks, their files and every item are counted (`deferred_tasks` with ids,
`visible_count`, `wire_bytes`, `submission_ids`; `deferred_files` per task;
`remaining_items`) and served as restore pages: the deferred tasks, their files, then the items newest
first (`created DESC, id ASC`), each page a JSON array of whole records of
one kind up to 256 KiB, and no page for a kind without any. With no task
left out there is no `deferred_tasks` (the server refuses an empty one).
One `memory.history.request` streams every page from the one it asks for to
the last, as gzip frames (`gzip-binary-v1`) or JSON chunks (its
`max_bytes`, 128 MiB of history, is far past what 30 days hold).
`session.created` must echo the history and the revision. A
`memory.update` (whole or chunked) is applied as macOS applies it (a retry
of the last update id with the same digest is answered again, a different
one is `storage_failure`; a base other than the current revision is
`revision_conflict`; task ids must be allocated), written to
`journal.jsonl` and fsynced, then answered `memory.updated`. The journal is
folded into `memory.json` (temporary file, fsync, rename) when the store
opens, when a session begins and past 8 MiB; a line a crash cut short was
never answered and is dropped. Items and tasks older than 30 days are
pruned as macOS's SQL prunes them, at each offer.

A task lives no longer than its session, as on macOS. The server works
through every open task it is offered, `queued` as well as `active`, so
one left open would be taken up in a later session when that session's own
task is done. `Session::end` therefore makes every open task `done`, with
the reason `paused`, or `appQuit` when Skydive quits; a fresh session makes
those of one that never ended (a crash) `done` with `unexpectedExit`, in
the same write that begins it. The server still sees them, with their
reason, and the user can ask for one again.

A dropped transport or
`task_state_conflict`, or the server closing the session as
`server_closed` or `expired`, resumes up to three times (1, 2, 4 s) by the
one path; a resume the server refuses is "Couldn’t restore the
conversation". "Reset Skydive's
memory" (Settings → Skydive → Memory) clears every account's state while no
session runs.

**UI.** The status pill has a words slot of fixed width (ellipsis, a dim
remark beside the title) and, for the whole turn, the turn's button (Pause,
Resume, Continue task, or Pause inert while a pause Resume cannot end)
in a slot as wide as its widest label, and Stop: its size changes only when
its controls do. Its words by priority: the issue (a card), the review
("Next: …", bar), the start ("Choose a screen to share", "Connecting…",
"Reconnecting…"), the pause and its reason, the user's control once it
lasted 250 ms ("Waiting while you use the computer"; "Continuing in a
moment" with a bar from full), a notice, the safety check, the title
(pulsing mark while thinking); with no turn, the lock, a notice, a done
task (✓ and its title, 4 s). Issues are macOS's titles (`issue.rs`) with a
plain line of what to do; the technical cause goes to the log. Buttons act
on release; a turn button that just changed ignores clicks for 400 ms.
Views ease into changes over 160 ms (a pill appearing, new words, the
halo's look) and draw bars, glides and the blossom's level (attack 50 ms,
release 250 ms) per frame; the fades and the shimmer keep still where the
desktop asks for reduced motion. The buttons and the composer's field are
gpui-base's: a button has a name for assistive technology and never takes
the focus from the field. A pill is as big as its content: the view lays it
out and says its size (`ui::pill::Fit`), and the shell gives the window that
size, puts the status pill under the composer and tells the session both
places. The composer so grows with its lines (up to eight). A window that
cannot change in place (the composer taking the keyboard; on layer-shell,
whose margin GPUI sets once, a status pill moving) is replaced by a new one
that is on the screen before the old one goes; only a composer giving the
keyboard back goes first, as the model may type at once. The composer's
draft belongs to the surfaces and survives its windows. Surfaces already on
the shared output stay when a session starts. After a session the halo
stays 1.5 s and fades over 1 s.

**Electron.** Settings page with macOS's control kinds; the sidebar
button; SIGTERM and a 30 s wait on quit.

## Decisions taken for Linux

- Only macOS's statuses and codes go on the wire. A click on Skydive's own
  pills, a relative move or click while the pointer's place is unknown, an
  unknown key and any other refusal before execution are
  `failed/invalid_command` followed by `client.error` ("Invalid Skydive
  command."); text the route cannot type and device errors are
  `failed/execution_failed`. The Linux reason goes to the log.
- The context adds, in macOS's optional slot between the text size and
  the save folder, only what Linux forces: the desktop is Linux under the
  Windows keyboard profile; Skydive's pills (and drawings, halo) are or
  are not in the picture; text outside the layouts is pasted or cannot be
  typed; virtual keys may miss compositor binds (wlr route); the
  developer debug panel when it is on.
- The offer sends `instant_connect: true` always and `dot_id` from
  `tbo/primary` when it is known by then; no `model`, effort `xhigh`; no
  queued `input` (there is no task list to resume from).
- The client sends no telemetry (`telemetry.report`). The offer still says
  `frame_telemetry: true`: frames carry their capture time.
- `computer.stop` and `computer.hangup` end the session: their result, the
  answers of what waited, `session.close`; the composer is ready again and
  a held start follows.
- A resume offers the whole state as `state_snapshot`, not a checkpoint:
  the server refuses `last_item_sequence` without "a resumed client
  snapshot".
- The memory is kept in a state file and a journal, not macOS's SQLite
  database: the server edits it for every step of the model (hundreds of
  edits a session), and an appended, fsynced line is what an edit costs.
- Reconnect when the transport drops, when the server asks for the
  committed snapshot and when it closes as `server_closed` or `expired`;
  `protocol_error` is "The conversation ended" with Try Again.
- Focusing the composer pauses the model (macOS's composer pause): what is
  held is let go, the running command and later ones are answered
  `interrupted/user_input`, `audio_clear` is sent and the mic pauses until
  focus leaves. The lock pauses the same way until unlock.
- The user's hand gets states macOS does not show (Suspect, User,
  Returning, Paused) and words for them: the witnesses are inexact and the
  pointer is shared, so a takeover must be visible, end by itself and be
  undoable. On the wire it stays macOS's codes.
- The real pointer is the agent's cursor (above, Hands); macOS's timings
  are for a drawn arrow and are not used.
- One vocabulary: Pause (until Resume), Resume (the pause ends), Continue
  task (the pause ends and, since it cut the model's work, the request
  "Continue the task "…" where you left off." goes, visible in the
  history; nothing else tells the model a pause is over), Continue now (a
  wait ends early), Stop. There is no Keep control: Pause is it.
- `computer.input.nack` is not sent.
- Esc never stops: it clears the draft, then gives the keyboard back.
  Stopping is the stop button and the stop shortcut.
- The open shortcut defaults to Ctrl+Alt+Space: Ctrl+Space is the input
  method's on Linux.
- Settings: Open/Stop/Pause/Continue shortcuts (portal bindings), Custom
  instructions, Mouse speed, Open with voice, Start with ChatGPT; a Screen
  sharing section with Forget. Debug overlay and task recordings are
  developer keys in `settings.json`, not on the page, as are the takeover
  figures (`takeover`).

See `TODO.md` for what is not done and why.
