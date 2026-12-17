# Skydive's desktop tests

`cargo test` (in `nix develop ./skydive-linux`) plays the whole protocol
against a real `Session` in-process (`src/session/scenarios.rs`): what is
cut, skipped or held, pause, reviews, resume, errors. It gives the session
the three things only a desktop makes: the shared monitor, hands that
reach it, and evidence of the user's hand. The desktop tests check those
three on real desktops, each a NixOS VM booting its compositor's own
session:

| What the desktop decides | sway | KWin | GNOME | niri |
| --- | --- | --- | --- | --- |
| How the share is granted | xdpw, no dialog | dialog, then a restore token | dialog, then a restore token | chooser, then a restore token |
| Input route | wlr virtual devices | portal + libei | portal + libei | wlr virtual devices |
| Text outside the layout | input method | clipboard paste | clipboard paste | input method |
| Witness of the user's hand | seat | seat and cursor | cursor | seat and cursor |
| What the stream is | SHM | SHM | SHM | SHM (niri main), at pixels |

Nothing here ships.

## Running

They need Nix and KVM on x86_64 Linux; no GPU and no display. Run them
one at a time:

```bash
nix build ./skydive-linux#checks.x86_64-linux.sway -L    # or kwin, gnome, niri
nix run ./skydive-linux#checks.x86_64-linux.gnome.driverInteractive   # the VM's screen and a Python prompt
nix run ./skydive-linux#desktop-test                     # in your own session
```

The last one runs the same test where you are, on your GPU and encoder:
answer the share dialog, and move the mouse when it prints `WAIT hand`.

A run's result is its log: `PASS check: detail` or `FAIL check: detail`
lines with the helper's stderr, and a screenshot of the VM on failure.

## The checks

`skydive-desktop-test` (`src/bin/`, `--features desktop-test`) stands
where the core and the server stand: a real `Session` takes the screen and
the hands, and its offer goes to a loopback server whose webrtcbin decodes
the video and answers on the data channel. The probe (`probe.py`, GTK4) is
the window it aims at: fullscreen, four coloured squares in an arrangement
no turn or mirror keeps, two text fields (`field2` takes no input method),
and a line on stdout for everything that reaches it. Every place the test
aims at is found in a decoded frame, so it never shares the helper's idea
of scale, place or turn.

`work`, the first start:

- **start**: the session is created with a picture within 60 s, by the
  desktop's route and cursor metadata.
- **see**: a decoded frame shows the four squares where the probe drew them.
- **point**: a click at each square's centre presses and releases in that
  square; a right click; a scroll down.
- **drag**: pressed in RED, moved with the button down in 2 or more frames,
  released in BLUE.
- **type**: `Hello, World! ñ Ω ж` in `field1`; ctrl+a and BackSpace empty
  it; `ok ñ ж!` streamed in four parts, as the model writes a text;
  `Hello, World!` in `field2` as keys of the layout.
- **own input**: the model kept control throughout, and every command was
  answered once.

`hand`, the second start in the same boot:

- **start** with no dialog: the portal restores the share (KWin, GNOME, niri).
- **hand**: during a 15 s sleep the test prints `WAIT hand`, and the VM's
  own mouse (QEMU's PS/2 mouse, `mouse_move`) moves: control goes to the
  user, the sleep is `interrupted/user_input`, control comes back, and a
  click in GREEN lands.

## Files

- `vm.nix`: the common machine, each desktop's NixOS module, and the test
  script. Each desktop declares its `route` and `cursor`, and the Python
  lines that `prepare` it (scale, GNOME's start) and `grant` its dialog.
  The helper runs as the unit `app-io.github.volandevovan.CodexSkydiveLinux`
  so that the portal knows it by its application ID, with
  `SKYDIVE_SCALER=cpu` (no GPU) and `SKYDIVE_ENCODER=x264enc`.
- GNOME has its scale in `/etc/xdg/monitors.xml` from login, as it keeps a
  user's choice: a change while the shell starts hangs its startup with an
  invisible pane over all input (gnome-shell LP #2174851). The test starts
  once the shell logs that it started, and closes the overview it opens.
- `probe.py`: the window. `atspi.py`: presses the dialog's buttons by
  their accessible names.
- niri is built as nixpkgs builds it, from main (SHM screencasts came
  after 26.04). It renders on no software EGL, so its VM has a virgl GPU
  drawn by llvmpipe on the host; screenshots there are `grim`'s.

## What is not covered

- The server (signalling, credentials, usage) and the UI: no overlay runs.
- Two monitors on the portal route, X11, Hyprland.
- A real GPU's DMA-BUFs and a hardware encoder: only `desktop-test` in a
  real session sees them.
