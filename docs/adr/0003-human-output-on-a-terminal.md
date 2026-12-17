# 0003 Human output on a terminal

Status: accepted, 2026-11-23.

## Context

SPEC.md section 1 said JC never runs gig by hand, so every command printed
JSON only. In practice JC does run `gig ls`, `gig show` and `gig doctor`
to check on orders, and reads pretty-printed JSON. A retro of five partjob
sessions also showed agents piping every read through `python3 -c` or
`| head` to turn the JSON into tables for JC.

## Decision

- stdout is a terminal: print a human view of the result. Otherwise print
  the JSON envelope, byte for byte as before. `--json` after the command
  forces the envelope on a terminal.
- The human view renders the same JSON value the envelope carries, so the
  two never disagree. `ls`, `show`, `doctor`, `package ls` and `draft ls`
  have their own views; every other command goes through a generic
  renderer (key/value rows, tables for lists, sections for nested values).
- The look follows docs/v2/TUI-DESIGN.md sections 2, 3 and 5 (colour
  roles, typography, glyphs) and the dashboard's chosen theme: status
  chips, `●` result lines, `└` trees, `muted` and `dim` inks, Nerd Font
  icons (off with `--no-icons` after the command or `tui.icons = false`).
  Section 16 there records how each view applies them. `NO_COLOR` turns
  colour off.
- On a terminal an error is one line on stderr: command, message, code.
  Exit codes do not change.

## Consequences

- Agents need no change: their shells are not terminals. The skill's gig
  reference says to add `--json` if a run ever shows a table.
- `gig --json ls` is a usage error (top-level flags conflict with
  subcommands); the flag goes after the command.
- A human view is not a contract. Scripts parse the JSON.
