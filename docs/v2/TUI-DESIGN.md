# gig dashboard design system

Status: agreed design, 2026-12-16. Implementation follows this file. It replaces the 2026-09-29 "editorial" design ([ADR 0004](../adr/0004-tui-redesign-on-ratatui.md)); sections marked "unchanged" point at that version, readable with `git show cf67484:docs/v2/TUI-DESIGN.md`. [TUI-SPEC.md](TUI-SPEC.md) governs behaviour; this file governs appearance.

Reference: Claude Code's terminal UI. A throwaway prototype of four layouts settled the look (variant D is this design); it ran on JC's own orders, so it stayed local and was deleted once this file and the code replaced it. Every rule is meant to be applied without taste: if a case is not covered, pick the nearest rule and add the case here.

Contents: 1 principles, 2 colour roles, 3 typography, 4 spacing, 5 glyphs, 6 frame and width classes, 7 header, 8 tiles, 9 Orders list, 10 Recent, 11 Detail, 12 Money and History, 13 bottom dock, 14 themes, 15 tests and artifacts, 16 printed output.

## 1. Principles

1. Content first; chrome lives in the bottom dock. Input box, command menu, dialogs, forms, the shortcuts panel and the theme picker all dock at the bottom. Nothing floats over the body, so there is no scrim and no popup placement.
2. Layers come from fills, not lines: `bg` for the page, `surface` for tiles, `sel` for the selected row. Lines (rounded, `border`) frame only the input box and docked panels.
3. One accent. It marks focus and "current": the `❯` marker, the focused input box or panel frame, the selected command, the chosen dialog option, the current month bar, the spinner, links. Nothing else is accent-coloured.
4. Status hues are semantic. They appear as tinted chips, as group-heading dots, on the owed value, on overdue days and on result-line bullets. Colour never carries meaning alone: every chip holds a word, every alarm a number.
5. Detail is shown in place first (the selected row expands), on a full-screen Detail view second.
6. Nothing char-wraps. Text fits, truncates with `…` by display width, or wraps prose at word or CJK-glyph boundaries.
7. Change form, not size: when width runs out, columns drop and tiles collapse (section 6.2) before anything is squeezed below its useful minimum.

## 2. Colour roles

Sixteen slots per theme (values in section 14.3). Usage, exhaustive:

| slot | used for | never used for |
|---|---|---|
| `bg` | page background, input box and docked panel fill | |
| `surface` | tile fill | text |
| `sel` | selected row band (all its lines, full width), focused form row, highlighted theme-picker row | anything that is not selected or focused |
| `border` | unfocused input box frame, docked panel frames (forms, shortcuts), chart baseline | text |
| `text` | primary content: values, slugs, titles, group labels, command names | |
| `muted` | labels, tree labels (`Next`, `Package`), counts, totals, dates, days, descriptions of the selected command, tile notes, status line text | the only copy of a value the user came for |
| `dim` | `└` tree glyphs, separators `·`, placeholders, unselected command descriptions, Recent bullets | anything that carries information on its own |
| `accent` | the list in principle 3 | |
| `key` | key letters in hints, the shortcuts panel and dialog footers | |
| `unpaid` | delivered: chip, group dot, owed value when > 0, overdue days; refusal result lines; validation errors; the destructive dialog frame (`/cancel`) | decoration |
| `warranty` | paid inside the warranty: chip, group dot; warning result lines; open client questions count | |
| `active` | in progress: chip, group dot; success result-line bullet | |
| `queued` | queued: chip, group dot; package status `checked` | |
| `archived` | archived and cancelled chips; quote-draft chip and group dot; the chip of a paid order past its warranty | |
| `bar` | chart bars of past months | text |
| `bar_now` | chart bar of the current month | text |

Chips are derived, not slots. For a status hue `h`: chip fill `mix(h, bg, 0.20)` in dark themes, `mix(h, bg, 0.16)` in light themes (dark: relative luminance of `bg` below 0.5, the split of TUI-SPEC.md section 7); `mix(a, b, t)` is `a·t + b·(1 - t)` per channel, rounded; chip text `mix(text, h, t)` with the smallest `t` in steps of 0.05 that reaches 4.5:1 on the chip fill (for the built-ins `t` is at most 0.35, so the hue stays recognisable). Computed once when a theme loads.

The dim rule (unchanged): `dim` is held to 3:1 and is never the sole carrier of a fact.

Overdue: `OVERDUE_DAYS = 14`; a delivered order at 14 days or more shows its days in bold `unpaid`.

## 3. Typography

- **Bold**: `gig` in the header; the selected row's slug; group labels; tile values; the Detail title and section headings; dialog and form titles; the selected command name; key letters; the current-month label and value in the chart; the owed value when > 0; overdue days. Never a whole row.
- **Underline**: links only (Short Links, Pan Share links, URLs). Underline always means "link".
- **Italic**: never (placeholders are `dim`, not italic).
- Reverse video, strikethrough and SGR faint: never.
- Case: sentence case for group labels (`Owed`, `In warranty`), Detail sections and dialog titles; lower case for status words (`delivered`, `in progress`) and tree labels. Status words use display labels, never enum spellings.
- Numbers: money grouped by thousands (`29,550`), right-aligned in columns, no decimals for CNY; compact form (`12.9k`) only in the chart.

## 4. Spacing

All units are cells.

| rule | value |
|---|---|
| page margin left and right | 1 |
| column gap in the list | 2 |
| tile gap | 2 |
| between tiles and list, between groups, before Recent | exactly 1 blank row |
| tree indent (expansion, Detail sections) | the `└` sits under the slug's first cell; labels start 3 cells right of it |
| tree label column | 9 cells (`Package` plus 2) |
| input box and docked panels | 1 cell margin left and right of the frame; 1 cell padding inside on each side |
| dialog | 1 blank row between the body and the question, none between options |

## 5. Glyphs

Every glyph below is in JetBrainsMono Nerd Font Mono (checked with `fc-list :charset=<cp>`), so the terminal draws it from the primary font at 1 cell. Claude Code's `⎿` (U+23BF), `✻` (U+273B) and `⏵` (U+23F5) are not in that font and fall back to fonts that draw them wide or as emoji; their replacements are listed.

| use | glyph | codepoint | colour |
|---|---|---|---|
| app mark in the header | `✶` | U+2736 | `accent` |
| selection marker, input prompt, chosen option | `❯` | U+276F | `accent` (prompt `dim` when unfocused) |
| group dot, result bullet, Recent bullet | `●` | U+25CF | status hue; Recent `dim` |
| tree branch (Claude Code's `⎿`) | `└` | U+2514 | `dim` |
| view indicator on the status line (Claude Code's `⏵⏵`) | `▸▸` | U+25B8 | `accent` |
| tile, Detail and form focus bar | `▌` | U+258C | `accent` |
| select field arrows | `‹` `›` | U+2039, U+203A | `muted` |
| spinner | `⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏` | U+280B.. | `accent`, 10 frames per second |
| frames | `╭╮╰╯─│` | | `border`, or `accent` when focused |
| chart | `▁▂▃▄▅▆▇█`, `─`, `┈`; `▒` for past bars under NO_COLOR (14.5) | | `bar`, `bar_now`, `border`, `dim` |
| separators, truncation | `·` U+00B7, `…` U+2026 | | `dim` |
| hidden rows of a scrolled list (`↓ 3 more`, `↑ 2 more`) | `↓` `↑` | U+2193, U+2191 | `muted` |
| arrow keys named in hints and the shortcuts panel (`↑↓ preview`, `←→ pick a month`) | `↑` `↓` `←` `→` | U+2191, U+2193, U+2190, U+2192 | as the hint |

Nerd Font icons (decided by JC, 2026-12-16): the dashboard is drawn for a Nerd Font. Icons come from the Font Awesome BMP range (U+F000..U+F2E0), stable in Nerd Fonts v2 and v3 and already proven in JC's tmux; each is 1 cell.

| thing | glyph | codepoint | where, colour |
|---|---|---|---|
| tool | wrench | U+F0AD | before the slug, `muted` |
| cv_ml | eye | U+F06E | before the slug, `muted` |
| data_processing | database | U+F1C0 | before the slug, `muted` |
| research_writing | book | U+F02D | before the slug, `muted` |
| custom | cube | U+F1B2 | before the slug, `muted` |
| quote draft | pencil | U+F040 | before the slug, `muted` |
| delivered | exclamation-circle | U+F06A | inside the chip, before the word, chip text colour |
| paid | shield | U+F132 | inside the chip |
| in progress | cog | U+F013 | inside the chip |
| queued | clock-o | U+F017 | inside the chip |
| archived | archive | U+F187 | inside the chip |
| cancelled | ban | U+F05E | inside the chip |
| draft | pencil | U+F040 | inside the chip |
| Owed tile, Received tiles | money | U+F0D6 | before the tile label, `muted` |
| Client Package, Delivery Artifact | file-archive-o, paperclip | U+F1C6, U+F0C6 | before the item in the expansion and Detail, `muted` |
| link | link | U+F0C1 | before Short Links and Pan Share links, `accent` |

With `--no-icons` (`tui.icons = false`) every icon and the space after it disappear, so columns close up; the words always stay. Banned, because fonts draw them as emoji or 2 cells next to CJK: `⏺ ⎿ ✻ ⏵ ○ ◆ ★ ✓ ✕ ✗ ■ □`.

## 6. Frame and width classes

### 6.1 Frame

| rows | content |
|---|---|
| 0 | header (section 7) |
| 1 | blank |
| 2 .. | view body |
| bottom | dock: activity line (1 or 2 rows), input box (3 rows) or one docked panel, status line (1 row) |

The activity line keeps 1 row when it has nothing to show (a blank row between the body and the input box): a result appears and expires 8 s later, and a 0-row line would move the whole body up and down each time. It takes 2 rows only with a spinner and a result at once.

Minimum 60x16. Below it the screen is `bg` with one centred `muted` line `gig needs 60x16, this is 52x14`; `q` (and `Ctrl+C`) still quits, `Ctrl+L` redraws, and every other key and every mouse event is ignored, so nothing is answered unseen. A dialog or form that was open stays as it was and takes keys again once the terminal is big enough.

`bg` is painted on every cell of every frame. After drawing, the cell right of each 2-cell glyph is reset so a CJK title that moves one cell left never leaves half a glyph behind (unchanged rule, 2026-09-29 section 14.4).

### 6.2 Width classes

`WidthClass { Compact, Narrow, Medium, Wide }` from the terminal width `W`; `TallEnough` is `H >= 24`.

| class | W | tiles | Orders row columns |
|---|---|---|---|
| Wide | >= 140 | 3 side by side | marker 2, type icon 2, slug 28, chip 15, days 5, price 9, title rest, next action 25 (right of the title) |
| Medium | 100 .. 139 | 3 side by side | marker 2, type icon 2, slug 26, chip 15, days 5, price 9, title rest |
| Narrow | 80 .. 99 | 3 side by side | marker 2, type icon 2, slug 24, chip 15, price 9, title rest; days move to the expansion's `Next` line |
| Compact | 60 .. 79 | collapsed into the header (section 7) | marker 2, slug 22, short chip 10, price 8, title rest (no type icon) |

Columns are 2 cells apart (section 4); the widths above leave the gaps out. Chip widths include the status icon and its space; with `--no-icons` they are 2 cells narrower, the type icon column goes, and the title gets the cells. The next action column is 25 cells so the longest next action, `await client confirmation`, stays whole (24 cut it by one cell, issue 03); `warranty until 2026-12-31` reads `warranty until 12-31` there and on the `Next` line.

Short chip words (Compact only): `owed`, `paid`, `doing`, `queued`, `draft`, `closed`. When not `TallEnough`, tiles collapse into the header at every width. They also collapse while the dock leaves the body fewer than 8 rows (tiles 3, the blank row, and 4 list rows for the selected row between its count lines): a tall dialog or the command menu would otherwise squeeze the list down to its count lines, hiding the order the dialog acts on (issue 04, the archive dialog at 80x24).

## 7. Header

Row 0: ` ` (margin), `✶` (`accent`), 1 space, `gig` (bold `text`), 2 cells, the view name (`muted`: `orders`, `money`, `history`, `settings`, or the slug in Detail). When no tiles are on screen (tiles collapsed, or a view without tiles: History, Detail, Settings), the right side shows the owed chip (` owed 2,600 `, `unpaid` chip colours, bold, 1 cell of padding inside) then, 2 cells on, `Dec 0 · 2026 44,700 CNY` in `muted`, and the 1-cell margin. Otherwise the right side is empty. Nothing owed: `owed 0` in `muted`, no chip. NO_COLOR: `[owed 2,600]`.

When the row is short, the right side drops ` CNY`, then the year, then the month, keeping the whole view name. If even the chip alone does not fit beside the whole name, the chip stays and the name is cut with `…`, down to 12 cells; below that the chip goes.

## 8. Tiles

Three tiles: **Owed**, **Received in <Mon>**, **Received in <year>**. Width `(W - 2 - 4) / 3`, the remainder to the last; 3 rows each, fill `surface`, 2 cells padding left:

- row 1: label, `muted`;
- row 2: value with ` CNY`, bold; `unpaid` for Owed when > 0, else `text`;
- row 3: note, `muted`: `2 orders · take-home 1,560`, `take-home 0`, `take-home 26,820 · 9 months`.

The label has the money icon before it (section 5). The values, the chart and Money's outstanding and awaiting-payout totals count the label currency only (the one most orders are recorded in); another currency's amount leads the tile's note as `+50 USD`, so a narrow tile keeps it longest, and the chart's header names the currency it plots. Text keeps 1 cell clear of the tile's right edge. A note too long for its tile drops its parts from the end, whole (`2 orders` at 80 columns), and only a lone part is cut with `…`. Clicking the Owed tile selects the first Owed row; the other tiles open Money.

## 9. Orders list

- Group heading: `●` in the group's hue, 1 space, label bold `text`, 2 spaces, `2 · 2,600 CNY` in `muted`; a group that mixes currencies totals each apart, by currency code (`3 · 2,000 CNY · 50 USD`), as `gig ls` does. Groups and their hues: Owed `unpaid`, In warranty `warranty`, In progress `active`, Queued `queued`, Quote drafts `archived`. A quote draft has no price, so its heading shows the count alone (`Quote drafts  1`). Counts and totals are of the rows shown, so a filter changes them. Empty groups are not drawn. The `●` sits in the marker column. With no orders at all: one `muted` line `no orders yet · /new registers one`; when a filter hides every row, `no order matches the filter · esc clears it`.
- Row: columns of section 6.2. Slug `text`; chip as section 2; days `muted` (bold `unpaid` when overdue); price `text` right-aligned, `·` in `dim` when unset; title `muted`, truncated with `…`. A paid order whose warranty has ended (next action `archive`) keeps the word `paid` with the `archived` chip colours: `warranty` means "inside the warranty". A quote draft row: pencil type icon, slug, chip `draft` (pencil, `archived` colours), age in days, price `·`, title; at Wide its next action cell is `·` in `dim`.
- Selected row: `sel` band across the full inner width on every line of the row and its expansion; `❯` bold `accent` in the marker column; slug bold; title `text`.
- Expansion (selected row only), one tree:

```
 ❯ lake-sediment-paper-opt   delivered    0d     1,600  南方水库底泥重金属预测模型优化与《环境科…
   └  Next     await client confirmation                          p paid  y copy link  n note
      Package  full · sent · pan 12-16  pan.baidu.com/s/1AbCdEfGhIjKlMnOpQr_xYQ?pwd=x7k2
      Latest   12-16  Uploaded lake-sediment-paper-opt-v1.0.0 (11.9 MiB, 86 files)
      Client   2 open questions
```

  A confirmed order whose platform payout is not recorded adds ` · awaiting payout` to its next action, here, in Detail's `Next`, in the Wide next-action column and in `gig ls` (an archived one, with no action left, reads `awaiting payout`), as `gig show` does.

  Labels `muted`, values `text`, links underlined `accent`, key hints right-aligned on the `Next` line (key bold `key`, label `muted`, 2 cells between hints). The hints are the keys that apply in the order's state (`s start`; `u upload` with a checked package; `p paid`; `A archive` or `k score`; `y copy link` when there is a link; `n note`; `e JOB.md` in progress when `.gig/JOB.md` exists). Keys and words come from the command registry, which drops a hint whose command does not apply (TUI-SPEC section 5), so a hint never offers what its key would refuse. When the value would not fit whole, hints go, the last first, before the value is cut. Lines without data are left out; at most 5 lines, the two newest packages (legacy ones left out). A Package line reads `kind · status · channel MM-DD`, `checked` in `queued`; the file-archive icon before it, the link icon (`accent`) before its link. A Pan Share shows its `?pwd=` link whole when it fits, else truncated in the middle keeping the last 10 cells; a Short Link is cut the same way. A Folder Copy has a path, no link: the path in `muted`, no link icon, not clickable. Where the row has no days column (Narrow, Compact) the days follow the `Next` value as ` · 26d`, styled as in the column. Open client questions: the count in `warranty`, the words `text`.
- A selected quote draft expands to `Material` (its material path, `·` in `dim` when none; the age follows at Narrow and Compact) with the hints `P promote  enter NOTES.md`, and `Notes` with the last non-blank line of its NOTES.md, a leading `- ` dropped and a leading date shown as `MM-DD` like the `Latest` line.
- Scrolling: the list scrolls as little as keeps the selected row and its expansion visible. A `↓ 3 more` line in `muted`, at the slug column, counts the rows hidden below and sits right under the last row shown (a trailing blank line or heading is left off). Rows hidden above are counted the same way by a `↑ 2 more` line at the top (issue 03: a list scrolled past the Owed group otherwise looked complete). A window that starts inside a group repeats that group's heading under the `↑` line; it never starts on a blank line. A selection taller than the rows available shows its row and as much of its tree as fits. When the rows cannot hold the selected row with the lines around it (the command menu or a dialog at 80x24, a tall dialog at 60x16), the row stays and the rest gives way in this order: the repeated heading, the `↑` line, the `↓` line, the tree (issue 04).

## 10. Recent

Heading `Recent` bold `text`, then one row per item, newest first, while rows remain above the dock: `●` `dim`, date `MM-DD` `muted`, 2 cells, slug `text` (24 cells), 2 cells, what happened `muted`, truncated. What happened, by source: `created`, `started`, `delivered`, `paid 1,600`, `received 1,600`, `sent full via pan`, `check rejected: <detail>`, `preview sent`, `warranty until 12-31`, a note's first line. Not drawn with fewer than 4 free rows (the blank row before it, the heading and 2 items), nor while the list is scrolled.

Cases decided in issue 03: Recent lists only the orders the list shows, so a filter narrows it too; a click on an item selects its order. Items sort on their stamp as text, so a bare date (`paid_at`, `received_at`) counts as the start of its day; items at the same instant keep source order (dates, sends, events, notes). A `preview_sent` event whose preview package has a send is not listed again (the send names the channel); a `payout_received` event whose date equals `received_at` is not either. Only the latest `warranty_start` set the warranty end on record, so it reads `warranty until <end>`; earlier ones read `warranty from <start>`. A price-less order reads `paid`, `received`.

## 11. Detail

Full screen under the header. Title bold `text` (wraps to 2 lines at most), then the meta line: chip, `cv_ml · xianyu · 1,600 CNY · cut 60% · take-home 960 · warranty until 12-31` in `muted`. Then sections, one blank row apart, each a bold heading with a `muted` count and a tree body as in section 9. Actionable items (packages, artifacts, links) take a focus: `sel` band and `▌` in `accent` at the left margin; `↑` `↓` move it. The page scrolls when longer than the body; `↓ n more` marks the rest.

```
 南方水库底泥重金属预测模型优化与《环境科学学报》矢量图修订
  delivered   research_writing · xianyu · 1,600 CNY · cut 60% · take-home 960

 Next
 └  await client confirmation · 0d                          p paid  y copy link  n note

 Client packages  2
▌└   lake-sediment-paper-opt-v1.0.0  full · sent · pan 12-16 · 86 files
       pan.baidu.com/s/1AbCdEfGhIjKlMnOpQr_xYQ?pwd=x7k2
       lake-sediment-paper-opt-preview-2026-12-14  preview · sent · oss 12-14 · 1 file
       go.jczhang.cc/4d5e6f70
```

Cases decided in issue 07:

- Width: the body of every view, inside the page margins (no prose measure: the `Next` hints and the links align right with the list's). The meta items wrap whole at their separators, under the text after the chip. Overdue days follow the `Next` value as ` · 26d`, styled as in the list.
- Sections, in this order, each left out when empty: Next (no count), Created files (section 5 `/new`, until Detail is left), Client packages, Delivery artifacts, Latest status (the last 3 JOB.md entries), Client questions, Requirement changes, Notes (the last 5; the count is of all), Scorecard (no count; `score 4/5` bold, the counts `muted`, packed at ` · `). The empty ones are named together after the last, `muted`, packed at ` · `: `no artifacts · no requirement changes · no scorecard (k records one)`.
- Tree: the `└` sits under the heading's first cell, the text 3 cells right of it; continuation rows of an entry hang under its text. Dated entries read `MM-DD  text` (`YYYY-MM-DD` outside the current year).
- A package is two items: its row, `file-archive icon, package id  kind · status · channel MM-DD · 86 files` (id `text`, the rest `muted`, `checked` in `queued`; the id is cut in the middle, keeping its last 10 cells, so the facts stay whole while it keeps 16 cells), and under it its link (link icon `accent`, the link underlined `accent`, cut in the middle keeping 10 cells). A Folder Copy shows its path in `muted` instead, no icon, not an item (CONTEXT.md: it has no link). An artifact is `paperclip icon, file name  MM-DD · uploader`, then its link likewise. Legacy packages are listed too (`legacy` in `muted`): Detail shows the whole record.
- Focus: `▌` in the page margin (column 0) on every row of the item, the band from there across the body. Detail opens on the first item with the page at the top; `↑` `↓` move the focus and scroll as little as shows the item; `PgUp` `PgDn` (10 rows), `Home`, `End` and the wheel (3 rows) scroll and leave the focus where it is. With no items, `↑` `↓` scroll one row.
- Scrolling: `↑ n more` and `↓ n more` (`muted`, at the tree's text column) take rows of their own and count rows. A page cut short never ends on a blank row or a heading, so the `↓` line sits under what it counts. Below 3 rows there are no counting rows.
- A quote draft's Detail: its title (the slug when it has none), the meta line `draft` chip, type, `4d old`, `material <path>`; Next `promote it once the client accepts the quote` with the `P promote` hint; then `NOTES.md  n` (its line count) and the file's lines as a tree, blank lines kept. Without the file: `no NOTES.md in <dir>`, `muted`.

## 12. Money and History

- Money: tiles (section 8), one blank row, then the chart and outstanding table, both unchanged from the 2026-09-29 design sections 11.2 and 11.3 except: no type glyph in the outstanding rows; the selected month and the selected outstanding row use the `sel` band and `❯`. The month drill-down (2026-09-29 section 11.4) lists its orders as rows of section 9 without expansion.
- History: the row of section 9 with two more columns at Medium and Wide: score (`3/5`, `muted`) and warranty end (`MM-DD`, `muted`); no expansion, `Enter` opens Detail.

Cases decided in issue 07:

- Money's tiles collapse into the header as in Orders (section 6.2). The chart keeps the 2026-09-29 geometry; its plot shrinks while the outstanding table needs its heading, header and two rows, and below one plot row the chart and its heading are left out. A picked month's drill-down stays without its chart (its heading names the month): the commands act on its rows first.
- The picked month: its slot on the `sel` band across every chart row, `❯` (`accent`, bold) in the cell left of its name, the name bold `text`. The 2026-09-29 accent underline goes: underline means link.
- The drill-down: heading `Received in June 2026` bold, the count `muted`, the month's total `muted` ending at the price column of the rows under it; then section 9 rows (no header row, as in Orders), `sel` band and `❯` on the selected one, `↑ n more` and `↓ n more` when it scrolls; a month without payments says `no payments in June 2026`.
- The outstanding table: heading as the drill-down's; header `order`, the currency, `since`, `title` (`muted`); rows `❯` 2, slug 22, price 6, days since delivery 5 (bold `unpaid` when overdue), title (`muted`, `text` when selected). The title stays at every width while it gets 10 cells: without the type glyph a row is 41 cells, and dropping the title at Narrow (the 2026-09-29 rule, made for a narrower class) left half the row empty.
- Under the outstanding table, when confirmed orders still wait for the platform payout (paid or archived, no `received_at`), one line apart from received money: `Confirmed, awaiting platform payout` bold `text`, then 2 cells, the count `muted`, 2 cells, the total with its currency `text`, 2 cells, `take-home 1,500` `text`. A narrow row drops the take-home whole, then the total, then the count, as a tile's note does; only the heading alone is cut, with `…`, so no figure shows cut short. The line sits one blank row under the table; where the table has 4 rows (80x24) the blank row goes and the line follows the table's selected row directly; only where the table would drop below its heading, header and one row (fewer than 4 rows) the line gives way, so the selected row is never hidden.
- When the body cannot hold both, the block holding the selection keeps its rows (the drill-down its heading and one row, the table its heading, header and one row) and the other is left out unless it gets as many: the selected row stays on screen.
- History leaves section 9's next-action column out at Wide (archived and cancelled orders, most of History, have none); score (3 cells) and warranty end (5) sit between the price and the title, a `dim` `·` when unset. The window scrolls as Orders' does, with `↑ n more` and `↓ n more`. Empty: `no orders yet · /new registers one`; filtered to nothing: `no order matches the filter · esc clears it`.

## 13. Bottom dock

### 13.1 Input box

A rounded frame 3 rows high across `W - 2`, fill `bg`. Frame `border`, or `accent` when focused. Inside: `❯` then 1 space then the text, so the text starts at column 5; unfocused it shows the placeholder `/ commands · f filter · ? shortcuts` in `dim`. The terminal cursor is the real cursor (`Frame::set_cursor_position`). In filter mode a `muted` count `3 of 9` sits right-aligned inside the frame. A kept filter stays in the unfocused box (`text`) with its count, so a filtered list never looks complete. Text longer than the box keeps its end. Settings takes every key itself, so there the placeholder names Settings' keys instead (`+ - step · enter type · esc close · ? shortcuts`; `enter save · esc cancel` while a value is typed). Money and Detail have no list to filter, so their placeholder leaves `f filter` out: `/ commands · ? shortcuts` (issue 07).

### 13.2 Command menu

Rows directly under the input box, up to 8 (`↓ n more` when more match): command name in a 14-cell column, then the description. Selected row: `❯` bold `accent` in column 1 (as in dialogs and the picker, so the highlight shows without colour too), name bold `accent`, description `text`. Other rows: name `muted`, description `dim`. A command that does not apply: name and description `dim`, the reason after the description in `dim`. Fuzzy-matched letters in the name are bold, so underline still means only "link". Names start at column 3 (the dock's text column), descriptions at column 17. The reason follows the description after ` · `; the description is cut with `…` first, so the reason stays whole. A highlighted command that does not apply: name bold `accent` (so the highlight shows), description and reason `muted`. When the highlight moves past the eighth row the window follows it; the row under the commands then counts both ends (`↑ 8 more  ↓ 6 more`, `muted`). No match: one `muted` row `no command matches /xyz`. The menu sits between the input box and the status line, which stays.

### 13.3 Dialog

Replaces the input box. Rounded frame in `accent` (`unpaid` for `/cancel`), fill `bg`. Inside, top to bottom: title bold in the frame colour; the target line (slug bold `text`, 2 cells, title `muted`); fact lines (`1,600 CNY` `text`, the rest `muted`); one blank row; the question in `text`; the options, `❯ 1. Yes` in `accent` for the chosen one and `  2. Change the amount or date` in `text` for the rest; the footer right-aligned on the last option's row: `esc cancel · ↑↓ or 1-3` in `dim`. Fact lines without a label start at the text column; labelled ones (the archive report's `from`, `to`, `blocked`, `dirty`, `large`, `unsent`, and `warning` lines in any dialog) put the label in a `muted` column as wide as the longest label plus 2. A `blocked` value is `unpaid`, a `warning` value `warranty`, the rest `text`. A `blocked` or `warning` value too long for its row wraps at word boundaries under the value column (it is a reason to read whole); other facts are cut with `…`. A link fact (the Detail package and artifact dialogs) is drawn as everywhere else: the link icon, the link without its scheme underlined `accent`, cut in the middle keeping its last 10 cells. When the dock lacks rows, the facts give way first (the last row shown becomes `↓ n more`, `muted`, counting the fact rows left out), then the target line, then the blank row; the question and the options stay. A dialog with one option (`/archive`'s OK) has the footer `esc close · enter`. Footers count digits up to 9 (`1-9`). Uploader options read `Upload with s3:r2`, `Upload with baidupcs`, and `Copy into folder:vm` for a Folder Copy.

### 13.4 Form

Replaces the input box. Rounded frame in `border` with the form title in the top edge (bold `text`), fill `bg`. One row per field: label right-aligned in 14 cells (`muted`), 2 cells, value (`text`). Focused field: `sel` band across the inner width, label `text`, `▌` `accent` at the left inner edge, the real cursor in the value. Placeholders `dim`. Select `‹ cv_ml ›`, toggle `[x] yes` / `[ ] no`. A multi-line field shows up to 4 lines in place (ratatui-textarea) and grows the form; `Ctrl+E` opens `$EDITOR`. Validation under the field from the value column: `! reason is empty` in `unpaid`. Footer row: `tab next · ctrl+s submit · ctrl+e editor · esc cancel`, keys `key`, words `dim`.

Cases decided in issue 05:

- Columns: the label column starts at column 3 (the dock's text column), so values start at column 19; the value keeps 1 cell clear of the frame's right edge. A long single-line value scrolls to keep the cursor in view while focused and is cut with `…` otherwise; a multi-line value wraps at word or CJK-glyph boundaries.
- The title names the target after `·`, in sentence case like a dialog title: `Record payment · lake-sediment-paper-opt`, `Add a note · …`, `New order`, `Promote quote draft · pcb-defect-yolo`.
- The focus band covers every row of the field, its validation row included, and the `▌` marks each of them. A locked field (the slug and `from draft` when promoting) draws its value in `muted` and takes no focus.
- Placeholders show whenever the field is empty, focused or not; the cursor then sits on their first cell.
- `ctrl+e editor` is in the footer only while a multi-line field has the focus: elsewhere `Ctrl+E` is the line editor's end-of-line. The footer keys are buttons, as hints are.
- When the dock lacks rows, multi-line fields give way first (the unfocused ones, then the focused one, down to 1 row each), then the fields around the focused one scroll out, counted as `↑ 2 more` and `↓ 3 more` (`muted`) right-aligned in the frame's top and bottom edges, then the footer. The focused field always stays.
- There is no text selection (it would need a highlight, and reverse video is banned): `Shift` with the cursor keys moves as without it. `Ctrl+U` deletes to the start of the line, as in the input box.

### 13.5 Shortcuts panel and theme picker

- Shortcuts (`?`): replaces the input box, no frame, up to three columns of `key  description` (key bold `key` in a column as wide as that column's widest key, 2 cells, description `muted`), grouped `global`, `order`, `package`; the current theme name in the last row (`theme gig-dark (auto)`, `muted`); every key but `↑` `↓` `PgUp` `PgDn` closes it and does nothing else (those four scroll a panel that overflows the dock, and close it when it fits). The groups flow down the columns, column after column, as short as the column count allows; a heading (bold `text`) never ends a column. The column count follows the width and the dock's room: the most columns that show every description whole and fit, else the most that cut none below 12 cells and fit, else the most that cut none below 12 cells (2 at 60 columns, 3 from 80 for Orders; Detail, with its `pgup pgdn`, takes 2 at 80). A panel taller than the dock allows shows what fits and counts the rest on the theme row (`↓ 7 more`, `muted`, right-aligned); the wheel and `↑` `↓` (one row) and `PgUp` `PgDn` (a screen) scroll it, and every other key closes it. Columns start at column 3, like the dock's other text. Orders adds a `draft` group (`D` new draft, `P` promote); Money and History, whose order keys act on their selected row too (TUI-SPEC section 5), add their own group after `order` and `package`: `money`, `history`; Settings shows `settings` and the global keys it honours. A click outside the dock closes it.
- Theme picker (`T`): replaces the input box, rounded frame `accent` with title `theme`, one row per theme: name, then a five-swatch strip (bg and text as `Aa`, accent, unpaid, warranty, active, 2 cells each); a picker that writes `tui.theme` starts with an `auto` row carrying the swatches of the theme `auto` shows; the highlighted row on `sel`; files that failed to load are `dim` with the error. The whole screen previews the highlighted theme.

Cases decided in issue 07:

- Picker rows start at column 3: `❯` (`accent`, bold) on the highlighted row, its name bold; the name column as wide as the longest name (8 to 20 cells); a tag column of 7, `current` in `accent` for the theme the key held at opening, `file` in `muted` for a user theme; then the swatches, the first `Aa` in the theme's text on its bg (a `██` in the bg or the text colour would vanish on a dock of the same lightness, so neither has a block of its own), the others `██`, 1 cell apart. A broken file: its name `dim` and `! <error>` in `muted`, since `dim` never carries a fact alone; it takes no highlight.
- The title ` theme ` sits bold in the top edge in `accent`. Up to 12 rows show; more scroll with the highlight, counted as `↑ 2 more` and `↓ 3 more` (`muted`) right-aligned in the top and bottom edges, as a form's fields are. The last inner row is the footer `↑↓ preview · enter keep · c copy · esc restore` (keys `key`, words `dim`); its keys are buttons.
- Settings, restyled to this file's rules: the cursor row's bar is `▌` in `accent` (as a focused form field's), on the `sel` band with its help and error lines; an empty value reads `not set` in `dim`, no italic.

### 13.6 Activity line

Above the input box, 0 to 2 rows:

- spinner row while an upload runs: spinner, `Uploading lake-sediment-paper-opt-v1.0.0…` in `accent`, then `(12s · 34.2 / 80.0 MB)` in `dim`; the same row (spinner, text in `accent`) while a slow call blocks the UI thread (a package dry run, an archive preview, a scaffold);
- result row: `●` in `active` (done), `unpaid` (refused) or `warranty` (warning), then the message in `text` (a link after it underlined `accent`; a click copies it); refusals quote gig-core's message verbatim, which already names the kind of refusal, `invalid state: paid needs delivered, order is queued`; the code (`invalid_state`) is for agents and stays in the JSON. A refresh error shows here in `unpaid` until the next refresh succeeds, under any newer result.

The bullet sits at column 3, under the input box's `❯`; the message starts at column 5. Messages are cut with `…`, never wrapped.

Cases decided in issue 06:

- The upload's words name the package id (the source can be the zip or, for a Folder Copy of a one-PDF preview, the PDF) or the artifact's file name; a Folder Copy reads `Copying <id> into folder:vm…`, as its dialog option does. Before the uploader's first report the figures are the time alone, `(12s)`. Time reads `12s`, `3m 07s`, `1h 02m`; bytes are both in the total's unit with one decimal (`34.2 / 80.0 MB`, `300 / 900 B`).
- A short row cuts the words with `…` before the figures, which are what changes; the figures go only when they would leave the words fewer than 12 cells.
- A slow call on the UI thread takes the spinner row while it runs, over an upload: the UI thread is blocked, so the upload's row could not turn anyway. The activity line stays at 2 rows at most.
- A result line's link keeps at least 22 cells (a Short Link, `go.jczhang.cc/0a1b2c3d`, whole): the words are cut first. A link longer than its room is cut in the middle keeping its last 10 cells, as section 9 cuts links, so a Pan Share keeps `?pwd=` and its code.
- The quit dialog during an upload (TUI-SPEC section 6) has the order as its target line and no facts, since the spinner row above it says what is going out; its frame is `accent`, as it starts on and `Esc` chooses the safe option.

### 13.7 Status line

Last row, from column 3 to `W - 3` (the input box's text columns). Left: `?` bold `key` and `for shortcuts` `dim`, 3 cells, `▸▸` `accent`, the view name and `· tab to switch` in `muted` (Settings and Detail: `settings` or `detail` and `· esc to go back`). Right-aligned: the theme name (`gig-dark (auto)` when following the terminal) and `· refreshed 2s ago` in `dim` (`2s`, then `4m`, then `1h`; the loop wakes when the text changes); `· mouse off` appears when capture is off. When the row is short, parts go in this order, the halves always 2 cells apart: `refreshed`, `· tab to switch`, the theme name, `for shortcuts`; `mouse off` stays. `?` and the view indicator are buttons for `?` and `Tab`.

## 14. Themes

### 14.1 Built-ins and selection

Built-ins, in this order: `gig-dark`, `gig-light`, `catppuccin-mocha`, `catppuccin-latte`, `tokyonight`, `gruvbox-dark`, `nord`, `dracula`. Selection, auto mode and the picker: TUI-SPEC.md section 7. Hue logic unchanged: the accent is each theme's signature hue that is not red, amber, green or blue; `active` is the theme's green.

### 14.2 Theme files

Unchanged from the 2026-09-29 design section 15, with 16 keys: the 15 old ones plus `active`, written after `warranty`. A file without `active` is invalid (`theme mocha-soft: missing key "active"`). The name `auto` is reserved for `theme = "auto"`: a file `auto.toml` is reported like a broken file (`theme auto: auto is reserved for following the terminal`).

### 14.3 Palettes

The 2026-09-29 palettes (section 16.2 there) are kept for every slot except `surface`, whose role moves from popup fill to tile fill, and the new `active`:

| slot | gig-dark | gig-light | catppuccin-mocha | catppuccin-latte | tokyonight | gruvbox-dark | nord | dracula |
|---|---|---|---|---|---|---|---|---|
| surface | `#1b1e23` | `#eeece5` | `#181825` | `#e6e9ef` | `#16161e` | `#1d2021` | `#3b4252` | `#21222c` |
| active | `#8fc26a` | `#2d6e1f` | `#a6e3a1` | `#28721c` | `#9ece6a` | `#b8bb26` | `#a3be8c` | `#50fa7b` |

`surface` changes only where a tile must stand out from `bg`: gig-dark (old `#0f1115`, too close to black), gig-light (old `#ffffff`, a tile must sit below a light page), catppuccin-latte (mantle), nord (nord1). The values must pass 14.4; adjust within the hue if a test fails.

Adjusted when the 14.4 test first ran (2026-12-16), each by steps of HLS lightness as in the 2026-09-29 section 16.5:

- catppuccin-latte `active` `#2a7a1e` -> `#28721c`: the proposed value measured 4.07:1 on `sel` and 4.43:1 on `surface`.
- nord `accent` and `bar_now` `#c2a3bb` -> `#c4a6bd`, `archived` `#a3adbf` -> `#a6b0c1`: nord1 as `surface` is lighter than `bg`, and the old values measured 4.43:1 and 4.45:1 on it.

With these, every built-in passes 14.4; chip text reaches 4.5:1 at `t <= 0.25`, and `surface` vs `bg` measures 1.05 to 1.24.

### 14.4 Contrast thresholds (a Rust test enforces all of them for every built-in)

- The 2026-09-29 thresholds (section 16.1 there), with `active` added to the 4.5:1 list, and without the `sel` vs `surface` bound (it served focused fields inside popups, which no longer exist).
- Chip text on chip fill >= 4.5:1 for `unpaid`, `warranty`, `active`, `queued`, `archived` (section 2 computes it; the test checks the result).
- `surface` vs `bg`: 1.04 to 1.40 (the proposed values measure 1.05 to 1.24). No `surface` vs `sel` bound: a tile is never selected, and the selection band never sits on a tile.
- `unpaid`, `warranty`, `active`, `queued` pairwise different, and none equal to `accent`.

### 14.5 256 colours and NO_COLOR

Unchanged from the 2026-09-29 design sections 14.5 and 14.6, plus: under NO_COLOR chips are drawn as `[delivered]` without fill, group dots stay as `●`, the selected row keeps `❯` and the bold slug. In 256 colours each slot takes the nearest index (cube or grey ramp) that keeps its rules of 14.4, given the slots placed before it: `bg` first, then `surface` and `sel` off `bg`'s index and within their ranges (so tiles never vanish into the page), the inks at their ratios on the three grounds, the four hues apart from each other and from `accent`, chip fills off `sel`'s index and chip labels at 4.5:1 on their fill. Where the palette has no such index the plain nearest one is used; every built-in theme meets 14.4 in 256 colours (tested).

## 15. Tests and artifacts

- `TestBackend` renders: every view and dock state at 60x16, 80x24, 120x36 and 200x50, for every built-in theme: no cell outside the frame, no panic; at 80x24 every Orders row shows at least 18 cells of title; the expansion never exceeds 5 lines; Recent is absent with fewer than 4 free rows; tiles collapse when `H < 24` and at Compact.
- Glyph test: every glyph the renderer emits is in the table of section 5 or is text content.
- Snapshot artifact: `cargo test -p gig-tui --test shots` writes SVGs of the fixture database to `target/tui-shots/<view>-<state>-<theme>-<W>x<H>.svg`, using a cell-to-SVG writer (JetBrainsMono Nerd Font Mono, LXGW WenKai Mono). `rsvg-convert` turns them into PNG for PR descriptions.

## 16. Printed output

ADR 0003's human views (`gig ls`, `show`, `doctor`, `package ls`, `draft ls`, and the generic renderer for every other command) print sections 2, 3 and 5 on the terminal's own background: what `gig <command>` shows on a terminal instead of the JSON document, which does not change. Cases decided in issue 08:

- Inks. Output is printed, not painted, so the terminal keeps its background and the inks that must read on any background are its own: `text`, `key` and links in its default colour (links still underlined, underline meaning link), `muted` and `dim` in its grey (SGR 90). Status hues and chip colours come from the dashboard's theme; `auto` takes `theme_dark`, since asking the terminal would need raw mode around every command and could swallow keys typed ahead. A chip carries its own fill, so it reads on a light terminal too. A background colour is written only under a chip. NO_COLOR writes no SGR at all: chips read `[delivered]`. `--no-icons` after the command (or `tui.icons = false`, `GIG_TUI_ICONS`) leaves every icon and the space after it out.
- Frame. No header, margin, band or dock: output starts at column 0, sized to the terminal's width (100 when unknown). Paths, links and package ids are printed whole, never cut, so they can be copied into the next command; a row may pass the width only by one of them.
- Result lines (section 13.6): `●` then the message in `text`. A dry run opens the output with `● dry run: nothing changed; add --yes to do it` (`warranty`), then a blank row; each warning closes it as `● warning: <text>` (`warranty`); an error is one line on stderr, `● gig show: <message>  (<code>)` (`unpaid`, command and code `muted`).
- `gig ls`: section 9's groups and headings, Owed, In warranty, In progress, Queued, then Closed (archived orders still waiting for their payout, and with `--all` every archived and cancelled order; its heading counts them without a total, since a cancelled price was never earned). Totals are per currency (`2 · 1,000 CNY · 50 USD`). Rows sorted by days in status, longest first (`gig ls` and the dashboard count the same calendar days on the local clock). No selection, so the marker column stays blank and every title is `muted`. Columns as section 6.2, except that days stay at every width (no expansion to move them into), the price takes 7 cells below 100 columns and 9 above, widened to the widest price on the page (a money cell is never cut), and the slug column widens to the longest slug while the title keeps 18 cells:

  | W | columns |
  |---|---|
  | >= 140 | marker 2, type icon 2, slug 28, chip 15, days 5, price 9, title, next action 25 |
  | 100 .. 139 | marker 2, type icon 2, slug 26, chip 15, days 5, price 9, title |
  | 80 .. 99 | marker 2, type icon 2, slug 24, chip 15, days 4, price 7, title (18 cells at 80) |
  | < 80 | marker 2, slug 22, short chip 10, days 4, price 7, title while it gets 10 cells |

  No orders: `no open orders · gig ls --all lists closed ones too` in `muted`.
- `gig draft ls`: the Quote drafts group of section 9 (pencil icon, slug, chip `draft` in `archived` colours, age in days, title or else material path, `muted`); with `--all`, groups Promoted and Dropped follow (chips `promoted`, `dropped`; a dropped draft shows its reason). No price column. No drafts: `no open drafts`.
- `gig show`: section 11 without focus or scrolling. The title bold, wrapped whole; the meta line: chip, then `#41 <slug>` in `text` and type, platform, price, cut, take-home, warranty end and a cancellation's reason in `muted`. Sections, each left out when empty: Next (the next action, `none` for a closed order, `· awaiting payout` while the platform has not paid out), Dates (created to cancelled, a label column), Paths (project, archive, materials), Client words, Client packages, Delivery artifacts, Requirement changes, Price history (`1,600 to 1,800  <reason>`), Notes (all of them), Events (the last 10, under `<n> earlier · gig show --json lists all`), Scorecard. Empty packages, artifacts, requirement changes, notes and scorecard are named together last, as in Detail. Dates follow section 11 (`MM-DD`, `YYYY-MM-DD` outside the current year), the warranty end in Next included. Prose and dated entries wrap at the width, at most 76 cells of text.
- A package or artifact is section 11's item, whole: icon, id, then its facts on the same row when both fit, else on a row of their own under the id; under it the link (link icon, the whole URL with its scheme, so the terminal can open it, then `until MM-DD` in `muted` when it expires) or a Folder Copy's path in `muted`. `gig package ls` is the Client packages section of `show`.
- `gig doctor`: the verdict as a result line, `● no problems` (`active`), `● 2 problems · 1 warning` (`unpaid`), `● 1 warning` (`warranty`); then Problems, Warnings and Fixed with their counts, each scope once with its messages as a tree under it. Messages carry paths, so they wrap at spaces only, continuation rows 2 cells in, and are never cut.
- Generic renderer: `label  value` rows, labels `muted` and padded to the widest; a nested value becomes a section whose body is a tree (a bold heading at the top level, a `muted` label deeper); arrays of objects become tables (header `muted`) or, when too wide, blocks; `status` values are chips; URLs are links with the link icon; long prose wraps in a tree under its label.
- Tests and artifact: the views have unit tests at 80 columns and wider; the E2E test `printed_views_fit_the_terminal_in_the_dashboard_look` runs `gig` on a pty 80 and 120 columns wide over a fixture database, checks the width rule above, `--no-icons`, NO_COLOR and that `--json` prints the same bytes as a pipe, and writes each screen as SVG to `target/cli-shots/<view>-<theme>-on-<dark|light>-<W>.svg` (gig-dark on a dark and a light terminal, gig-light on a light one), for `rsvg-convert`.
