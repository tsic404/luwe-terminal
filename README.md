# luwe-terminal

`luwe-terminal` is the terminal emulator of the LUWE desktop. It runs local
command-line shells in the current user's graphical session, with one child
process per tab.

## Where it sits

- Started by the user from the shell, or by `luwe-files` through `luwe-session`
  with a directory to open.
- Each window belongs to the login that started it. Each tab owns its own PTY,
  child process, screen, scrollback, and input context.
- The user's command interpreter interprets commands; the terminal interprets
  terminal control sequences, and the desktop shell only manages the desktop
  interface.
- Receives a verified directory from the session agent and enters that object
  before it runs the child process.

## Design intent

- Keep operations inside their tab: closing a busy tab asks first and reclaims
  only what that tab supervised, while other tabs and the login keep running.
- Preview multi-line or control-character pastes before they reach the child,
  and cancel rather than paste into a different tab when the target is gone.
- Treat input-method pre-editing as part of the current tab: only committed
  text is sent, and switching focus clears the old composition.
- Keep output and scrollback bounded per tab so a slow tab cannot block the
  others.

## What it will not do

- Interpret command syntax, or act as the user's command interpreter.
- Fall back to the home directory when the requested directory fails
  verification, or open a host terminal instead.
- Read the shared clipboard or start external applications because terminal
  output contained control sequences.
- Provide remote protocols, image extensions, persistent replay, or a
  multiplexing service in the first version.

## Status

The backend and the GTK 4 window are implemented in Rust:

- PTY supervision, child lifecycle, resize and confirmed tab close, with
  independent state per tab.
- A terminal screen model covering UTF-8, wide and combining characters,
  common CSI/OSC sequences, alternate screen, scroll regions and bracketed
  paste. Title, hyperlink and blocked clipboard-request events are surfaced
  without side effects; scrollback is bounded per tab.
- Window and tab state, paste previews for multi-line or control-character
  input, busy-close confirmation and per-tab input-method pre-editing.
- A native GTK 4 window with a tab bar, status bar, narrow-window layout,
  rendered terminal screen, paste preview dialog, busy-close dialog and
  input-method context binding. The terminal screen is drawn from the
  backend's `ScreenSnapshot` with Cairo/Pango; selection copy, bracketed
  paste, blocked clipboard notices and explicit hyperlink opening are wired
  to the controller.
- Files directory handoff built from the Files semantic fields through a
  replaceable `LocationAdapter`. The directory object, mount instance, path
  binding and traversal permission are checked before the child enters the
  directory and again immediately before `execve`; failed handoffs start no
  child and do not fall back to the home directory.

`luwe-sdk` has not published Rust or GTK 4 packages, so the window uses native
GTK 4 (`gtk4` crate) and Cairo/Pango directly rather than SDK widgets or visual
packages. The input-method binding gives each focus or tab a fresh
`IMMulticontext` session and drops pre-edit and commit signals from abandoned
compositions; it was exercised with a real ibus-libpinyin daemon on Xvfb
during development, and independent desktop QA still applies. Live
Session/Files integration waits for their handoff implementation and is
currently exercised through test fixtures, not through the desktop session.

The authoritative behavior is the design in the project design repository
(`tsic/lume-design`, private; ask a maintainer for access), under
`luwe-terminal/`:

- `01-scope.md` — position, goals, in-scope and out-of-scope work, forbidden
  behavior.
- `design/contracts.md` and `design/modules.md` — the external contracts and
  module responsibilities.
- `usage/scenarios.md` and `usage/prototype.md` — how tabs, paste, and the
  directory handoff are expected to behave.
- `verification/criteria.md` and `verification/uat.md` — the criteria and user
  acceptance steps that settle whether it works.

Code and test traceability for the frozen design lives in
[`docs/dev/map.md`](docs/dev/map.md).

## Build, test and run

Prerequisites: a Rust toolchain, GTK 4 development libraries (`pkg-config`,
`libgtk-4-dev`) and a Linux user with a PTY (`/dev/ptmx`). The tests use
`/bin/sh`.

```bash
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --locked
make check   # runs the three commands above
```

Open the GTK 4 window (requires a display):

```bash
cargo run --
```

Run a command in a PTY on the current terminal, without the window (diagnostic
entry):

```bash
cargo run -- headless -- /bin/sh -c 'printf ok'
```

The binary also accepts `--version` and `--help`.

Keyboard shortcuts in the window: `Ctrl+Shift+T` new tab, `Ctrl+Shift+W`
close active tab (confirmation when the tab is busy), `Ctrl+Shift+V` paste
(preview for multi-line or control-character input), `Ctrl+Shift+C` copy
selection, and `Ctrl+PageUp` / `Ctrl+PageDown` switch tabs.

## Contributing

`make check` runs the formatter, lint and test commands listed above. No
contribution guide, release process or security policy is published yet; open
an issue here for now. No license has been declared.
