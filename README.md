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

**Design only.** This repository contains no code, no build, no package, and no
release, so there is nothing to install or run yet. The authoritative behavior
is the design in the project design repository (`tsic/lume-design`, private;
ask a maintainer for access), under `luwe-terminal/`:

- `01-scope.md` — position, goals, in-scope and out-of-scope work, forbidden
  behavior.
- `design/contracts.md` and `design/modules.md` — the external contracts and
  module responsibilities.
- `usage/scenarios.md` and `usage/prototype.md` — how tabs, paste, and the
  directory handoff are expected to behave.
- `verification/criteria.md` and `verification/uat.md` — the criteria and user
  acceptance steps that would settle whether it works.

## Contributing

There is no contribution guide, test suite, release process, or security
policy published yet; open an issue here for now. No license has been declared.
