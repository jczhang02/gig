# 0004 TUI redesign in the Claude Code style, on ratatui

Status: accepted, 2026-12-16. Supersedes the look of docs/v2/TUI-DESIGN.md
as of 2026-09-29 ("editorial") and TUI-SPEC.md section 7's exclusion of
terminal background detection.

## Context

JC finds the dashboard plain and awkward to use, and names Claude Code's
terminal UI as the look and interaction to aim for. The grill of
2026-12-16 confirmed five faults of the 2026-09-29 design: regions have no
boundaries, density is uneven (half-empty list, cramped detail pane),
hierarchy rests on weight and grey alone, the chart and popups look crude,
and one accent with no fills reads as colourless. JC allowed a full
redesign (views, keys, config and theme format may change) and allowed
Native Shell (nsh, longbridge/nsh 0.10.0) as the framework.

A spike in /tmp/nsh-spike embedded nsh-platform-tui 0.10.0 in a ratatui
0.30.2 app:

- nsh remaps every text and fill colour to the terminal's palette; the
  docs state "there is no way to opt a text or a fill out of the mapping".
  `#cba6f7` came out as `Magenta`, `#1e1e2e` as a surface step.
- No API suspends the terminal to run `$EDITOR` and resume.
- Release binary 52 MB against 0.8 MB for plain ratatui; clean release
  build 2 min 16 s against 8 s; 369 against 189 lockfile packages.
- nsh needs rustc 1.97; the system rustc is 1.94.1.
- nsh-compat: "No release is recorded yet: nothing is frozen."

## Decision

- Stay on ratatui 0.30 and crossterm 0.29. Add `ratatui-textarea` (same
  ratatui-core 0.1 and ratatui-widgets 0.3) for in-place multi-line fields.
- Take Claude Code's interaction model and visual language, adapted to a
  full-screen dashboard that refreshes every 2 s: a bottom dock with a
  rounded input box, a `/` command menu with descriptions, numbered-option
  dialogs, a status line, result lines with `●` and `└`, a braille spinner.
  Everything transient docks at the bottom; nothing floats.
- Layout "hybrid D" from a throwaway prototype of four layouts (local only):
  money tiles, one grouped Orders list whose selected row expands in place,
  and a Recent activity section in the remaining rows.
- Colour: one accent for focus and "current"; status hues as tinted chips;
  fills (`surface`, `sel`) give the layers. A new `active` slot gives
  orders in progress their own hue.
- `theme = "auto"` picks a dark or a light theme from the terminal's
  background (OSC 11) at start, on `r` and after `$EDITOR`; crossterm 0.29
  cannot deliver DEC mode 2031 change reports, so it does not switch live.
- Config keys, flags, env names and the theme file format change without
  aliases; old keys are ignored with one warning line.

## Consequences

- TUI-SPEC.md and TUI-DESIGN.md are rewritten; the 2026-09-29 versions stay
  in git history. Most of gig-tui's drawing code is rewritten; its data
  layer (`data.rs`, money, JOB.md parsing), settings schema and theme
  catalogue stay.
- A GUI or phone client is not enabled by this decision; nsh can be
  reconsidered for that once it records a frozen release and offers exact
  colours.
- CLI human output (ADR 0003) moves to the same visual language in a
  second phase.
