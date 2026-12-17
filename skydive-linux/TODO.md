# TODO

What macOS Skydive has that this client does not, and why. See
`DESIGN.md` for the decisions taken for Linux.

## Needs evidence first

- **Usage.** `server::transport::usage` reads `GET /backend-api/wham/usage`
  (`rate_limit.limit_reached`, `rate_limit.*.reset_at`,
  `credits.has_credits`); macOS's traces fetch the same shape. macOS's own
  usage pills (`Paused at N %`, `View usage`, `Add credits`, `Request more`)
  are not recovered: only "Using credits" and the reset time of "Out of
  usage" come from it. The reset time is given as hours and minutes left:
  the crate has no time zone database for macOS's "Out of usage until
  HH:MM".
- **`dot_id`.** The offer carries `session.dot_id` from
  `backend-api/tbo/primary` when that names an available model and has
  come by the time of the offer; it is asked once a run, and the offer never
  waits for it. The test account answers 200 with no `selection`, so the
  key has never gone to the server; whether the windows profile takes it is
  not known.
- **Held start's limits.** A kept answer is used up to 30 s: macOS used one
  of 56 s and the server closed that session 1.6 s after `session.created`,
  ones of 3 and 10 s worked. The real limit (the answer's
  `openai-cache-expires-at` says 5 h) and how the server treats a held
  offer that is never applied are not known. The held start does not react
  to a change of the ChatGPT account within those 30 s (no signal for it on
  Linux).
- **Memory attachments and JSON history pages.** `memory.attachment.*`
  (JPEG and WAV kept for items) and the JSON form of `memory.history.page`
  (base64 chunks, for a request without `stream: "gzip-binary-v1"`) are
  built from the binary's decoders and encoders. The server has never sent
  an attachment or asked for a page without the gzip stream, so neither
  shape has been seen on the wire. Gzip pages, edits, conflicts and resumes
  have. The order of `deferred_files` is the owners' newest first; macOS's
  is not sorted by any key seen.
- **The takeover's figures against the live service** (`docs/takeover.md`).
  Recordings show the server never sends a step while results of the last
  one are out, so holding commands up to 4 s delays the model instead of
  flooding it; a hold that long has not been seen live (the longest result
  so far took 0.94 s). After `interrupted/user_input` the model does not
  wait: it plans again 1 to 6 s later on a fresh picture, so a long pause
  answers a retry every few seconds. Continue task's request (`Continue the
  task "…" where you left off.`) names the task so that the model takes up
  the same one; whether the server then updates that task or opens a new
  one has not been seen (every typed input so far opened a new task;
  unfinished tasks come back through `history.resume`, not typed text).
  The stream's cursor rate the suspicion windows rest on is measured on
  headless KWin and GNOME only, not on niri or a real monitor.
- **The turn from the server's tasks.** `session::turn` reads the task
  states and item kinds recorded in the traces (`active`, `queued`, `done`
  with `success`; `reasoning`, `command`, `user_text`, `assistant_text`).
  A turn the server answers with no task at all and no `assistant_text`
  stays on until Stop; none has been seen. Other `done` reasons than
  `success` show no check.
- **Feel on a real desktop.** The VM tests check where the pointer lands
  and that the hands' own input never takes control; they cannot judge
  motion. The glide (its durations, the 90 ms settle), the smooth scroll
  (wlroots' `axis_stop` after a continuous source; libei's `scroll_stop`),
  the halo's easing against the real pointer, the pill's fades and the
  thinking shimmer's cost, and the composer window being made again when
  it takes or gives the keyboard (layer-shell cannot change that in place)
  want a person's eye on niri, sway, KWin and GNOME, and X11.

## Not built, by decision

- **Memory's encryption and task list.** The client keeps the server's
  tasks, files and items as the server sends them (items and files arrive
  already encrypted for the account; task titles and `user_text` do not)
  under `$XDG_STATE_HOME/codex-skydive-linux/memory/`, readable only by the
  user's own permissions. macOS adds a local Keychain-held key, shows the
  task list in a window, and resumes a deferred task from it; the client
  has no task list, and the offer's `input` stays empty.
- **Telemetry.** The client sends no `telemetry.report` (macOS's
  `startup`, `command`, `guardian`, `first_accepted_token`).
- **Reconnect on more causes.** The client resumes the conversation
  (`history.resume`, `last_item_sequence`, the whole state) when the
  connection drops, when the server asks for "the committed task snapshot"
  (`task_state_conflict`) and when it closes as `server_closed` or
  `expired`. macOS also reconnects on a usage checkpoint, an engine
  failure, a display or a settings change behind a server-side switch
  whose value is unknown; the client does not.
- **Model speed.** macOS's choice comes from a Statsig list whose values
  are not in the binary. The client sends `reasoning_effort: "xhigh"`
  (macOS's Default) and no `model`.
- **`computer.input.nack`.** The server refuses it on the windows profile.
  The model learns of the user's hand from `interrupted/user_input` and
  `skipped/stale_context` results only.
- **Keep focus in Skydive.** macOS's three choices decide whether typing
  goes to Skydive while it controls apps; on Wayland the composer has the
  keyboard only while the user gives it.
- **Tab to continue a review.** Wayland has no global key tap; the review
  card's **Continue now** and the continue shortcut
  (`codex-skydive-linux continue`) do it.
- **Esc twice to stop.** On Linux Esc goes to the composer only while it
  has the keyboard, where a second Esc by habit would stop a task the user
  meant to keep. Stop is the stop button and the stop shortcut.
- **macOS's drawn pointer and its timings.** The model moves the seat's
  one pointer (`DESIGN.md`, Hands), at a human hand's pace.

## Media, short of macOS

- **RTP header extensions.** The offer has transport-cc, sdes:mid and
  color-space by macOS's ids, plus abs-capture-time (which macOS does not
  offer and the server reads). macOS's libwebrtc also offers abs-send-time,
  toffset, video-orientation, playout-delay, video-content-type,
  video-timing and rid; GStreamer has no element that writes them.
- **Microphone level extension** (`ssrc-audio-level`): GStreamer's writer
  needs a level meta that the Opus encoder drops.
- **Bandwidth estimation.** libwebrtc's GCC is not in GStreamer. The video
  target follows a loss-based controller on the encoders that change their
  bitrate live (NVENC, VA-API); the software encoders run at the fixed
  target of the picture's size.
- **Encoder settings.** macOS's VideoToolbox settings (its profile, its
  real-time and frame-reordering choices) have no one-to-one counterpart;
  each GStreamer encoder gets the low-latency settings of its own kind.
