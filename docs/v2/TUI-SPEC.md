# gig tui spec

Status: agreed design, 2026-12-16 (grilled with JC; decisions after round 2 taken by the agent on JC's instruction). Replaces the 2026-09-29 spec, which stays in git history. Why: [ADR 0004](../adr/0004-tui-redesign-on-ratatui.md). Appearance: [TUI-DESIGN.md](TUI-DESIGN.md). Work items: `.scratch/tui-redesign/`.

## 1. What it is

A terminal dashboard for JC, the one human interface to gig. Agents keep using the JSON CLI; the dashboard is for what JC does by hand: see who owes money and what comes next, record payments and notes, score orders, register orders and quote drafts, send packages the agent has built. It never touches project files beyond what `gig new` already does.

- Crate `gig-tui` (Rust, ratatui 0.30 + crossterm 0.29, `ratatui-textarea` for multi-line fields), calling `gig-core` directly. Same state machine, same rules as the CLI.
- Reference: Claude Code's terminal UI (input box, `/` command menu, numbered dialogs, status line, result lines), adapted to a full-screen dashboard. Full screen (alternate screen), because the data refreshes every `--refresh` seconds.
- Entry: `gig` with no subcommand launches the dashboard when stdin and stdout are terminals; otherwise clap's missing-subcommand error, exit 2. `gig tui` stays as an alias.
- Flags (on bare `gig` and on `gig tui`): `--theme <name|auto>`, `--refresh <seconds>` (default 2, 0 disables), `--mouse` / `--no-mouse`, `--no-icons` (text labels without Nerd Font glyphs; it also goes after any other command, for its printed view), `--list-themes` (prints the theme names, one per line, and exits). Removed: `--light`. The dashboard is drawn for a Nerd Font (JC uses JetBrainsMono Nerd Font Mono).
- Inside a project directory it preselects that **Order**.

## 2. Screen

One frame, top to bottom: the header row; the body of the current view; the bottom dock. The dock holds, top to bottom: the activity line (results and the upload spinner, only when there is something to show), then either the input box or one docked panel (command menu under the input box, dialog, form, shortcuts, theme picker), then the status line. Nothing floats over the body.

Views: **Orders** (home), **Money**, **History**. `Tab` / `Shift+Tab` cycle them, `1`..`3` jump. The status line names the current view (`▸▸ orders · tab to switch`). **Settings** (`,`) and **Detail** (`Enter` on an order) are full-screen views that `Esc` leaves. Below 60x16 the dashboard shows only a size notice.

Focus is in one of three places: the list (default), the input box, or a docked panel. With the list focused, single keys act (section 5). With the input box or a panel focused, keys go to it; `Esc` returns focus to the list.

## 3. Views

### 3.1 Orders

- Tiles (when the terminal has at least 24 rows and the dock leaves the body at least 8 rows): **Owed** (delivered, not paid: total, order count, take-home), **Received in <month>**, **Received in <year>** (total, take-home).
- One list, grouped in this order: Owed (delivered), In warranty (paid; includes paid orders waiting for archive), In progress, Queued, Quote drafts (open drafts). Each group heading shows its count and total. Sorting inside a group: days in status, descending. Archived and cancelled orders are in History only (the `a` toggle is removed).
- A row: slug, status chip, days in status, price, title. A quote draft row: slug, chip `draft`, age, title.
- The selected row expands in place to at most 5 lines: next action with the keys that apply, up to two **Client Packages** (kind, status, channel and date, **Short Link** or **Pan Share**), the latest JOB.md status entry, open client questions (count). A selected quote draft shows its material path and the last NOTES.md line.
- Recent: the rows left below the list show recent activity across active orders, newest first: lifecycle dates (created, started, delivered, paid, received), package sends with channel, the events `check_rejected`, `preview_sent`, `warranty_start`, `payout_received`, and stamped notes. It covers the orders the list shows, so a filter narrows it too. Hidden when fewer than 4 rows are left.
- `Enter` opens Detail; on a quote draft, Detail shows NOTES.md.

### 3.2 Detail

Full screen, one column, the order's sections as trees: header (title, slug, type, platform, price and cut, warranty end), Next action, Client Packages, Delivery Artifacts, Latest status (last 3 JOB.md entries), Client questions, Requirement changes, Notes (last 5), Scorecard. `↑` `↓` move a focus marker over the actionable items (each package, each artifact, each link); `Enter` on an item opens its numbered dialog (upload, mark sent, copy link). The order's single keys (section 5) work here too. `Esc` returns to the list with the same row selected.

Cases decided in issue 07:

- A package's dialog (`Client package`, its id, kind, status, channel and date, link or Folder Copy path as facts) offers what applies: a checked package 1 Upload (then the uploader dialog, as `/upload`), 2 Mark sent by hand (then the channel dialog, as `/sent`), 3 No; a sent one with a link 1 Copy link, 2 No; a Folder Copy or a package sent by hand only OK, the question saying it has no link. While an upload runs, Upload is left out and a `warning` fact says `one upload at a time: <id> has not finished`, the rule of the `u upload` hint; an Upload chosen in any dialog while one runs is refused with that line. An artifact's dialog (`Delivery artifact`) offers Copy link or OK likewise.
- `Enter` on a link copies it at once, with a result line: its dialog would hold one option.
- `PgUp` `PgDn` `Home` `End` and the wheel scroll the page. With nothing to focus, `↑` `↓` scroll it.
- A quote draft's Detail shows its header (title, type, age, material), `Next` with `P promote`, and its NOTES.md whole, read at each refresh as the list's last line is; `P` works there.
- When the order leaves the view's list while its Detail is open (`/cancel` from Detail takes it out of Orders), Detail closes on the list with the neighbouring row selected, as the list does without Detail; it never goes on showing the neighbour under the order's name.

### 3.3 Money

Tiles as in Orders; a bar chart of money received per month, last 12 months, current month in the accent; the outstanding list (slug, price, days since delivery). Clicking a bar or pressing `←` `→` selects a month and lists the orders paid out in it under the chart; `Enter` on such a row or on an outstanding row jumps to that order in Orders (History when it is archived).

Cases decided in issue 07: with no month picked, `←` and `→` both pick the current month; they stop at the ends; a click on the picked bar or `Esc` drops it. `↑` `↓` move through the picked month's rows, then the outstanding ones, as one list; the commands act on the selected row of either. In a Detail opened from Money `←` `→` do nothing: another month would take Detail's order out of the list.

### 3.4 History

All orders including archived and cancelled, newest first, with status chip, price, scorecard score and warranty end. Typing in the input box filters it (`f`, as in Orders). `Enter` opens Detail.

## 4. Input box and command menu

- `/` focuses the input box with `/` typed: the command menu opens under it. `f` focuses it empty: the text filters the current list live (slug, title, platform; case-insensitive substring). `Enter` in filter mode keeps the filter and returns focus to the list; `Esc` clears it. While filtering, `↑` `↓` move the selection in the filtered list. `Backspace` over the `/` leaves the input box. A kept filter stays visible in the unfocused input box with its count; `Esc` with the list focused clears it.
- The command menu lists every command of section 5 as `/name` plus a one-line description that names its target (`Record a payment for lake-sediment-paper-opt`). Typing narrows it by fuzzy match on name and description: a name matches as a subsequence (a prefix or word starts outrank scattered letters); a description matches only where one of its words starts with the query, read on as typed, so `/pa` finds `package` but not `Pick a theme` (issue 07); a name match outranks every description match; `↑` `↓` move; `Tab` completes the name; `Enter` runs the highlighted command, so a partial name is enough, and with nothing matching it refuses (`unknown command /xyz`). Commands that do not apply to the selected order stay listed, dimmed, with the reason (`needs a delivered order`), and `Enter` on one shows that reason as a result line. Among equal matches the commands that apply come first, then section 5's order, so a bare `/` lists what can be done now.
- Placeholder with the list focused: `/ commands · f filter · ? shortcuts`.

## 5. Commands

Each command has a name in the menu and, where listed, a single key that works with the list or Detail focused. One registry (`commands.rs`) holds them; the keys, the menu, the shortcuts panel and the key hints on a row's `Next` line all read it. A command acts on the selected row: an order or a quote draft in Orders, the order in History, the outstanding order in Money, the order in Detail. One that does not apply (column "Applies to") does nothing but say why in an amber result line (`/paid needs a delivered order`). The column mirrors gig-core's rules; gig-core still decides. Every write goes through the gig-core function named; a refusal (`invalid_state`, `needs_check`, `secrets`, ...) is shown verbatim as a red result line and the view refreshes; nothing retries.

| Key | Command | Applies to | gig-core call | Flow |
|---|---|---|---|---|
| `s` | `/start` | queued or delivered (a revision) | `orders::start` | dialog: 1 Start, 2 No |
| `p` | `/paid` | delivered | `orders::paid` | dialog: 1 Yes (recorded price, paid today), 2 Change the amount or date (form), 3 No |
| `$` | `/price` | any order | `orders::price` | form: amount, reason |
| `c` | `/change` | active (not archived or cancelled) | `orders::change` | form: description (multi-line), price delta |
| `n` | `/note` | any order | `orders::note` | form: text (multi-line) |
| `k` | `/score` | paid or archived | `orders::scorecard` | form: 4 counts, score 1..5, note |
| `x` | `/cancel` | queued or in progress | `orders::cancel(yes=true)` | form: reason (required); then dialog: 1 Cancel the order, 2 Keep it |
| `A` | `/archive` | paid or cancelled | `archive::archive(yes=false)` | dialog listing blockers, dirty files, large files, unsent packages; 1 OK. The dialog says to have the agent archive. |
| `u` | `/upload` | a checked package | `packages::upload(yes=true)` | pick a checked package (numbered), then dialog: id, kind, size, resulting state; 1 Upload with `<delivery.uploader>`, 2..n each other uploader on offer (`baidupcs` when configured or on PATH, each `s3:<name>`, each `folder:<name>`), last No |
| `m` | `/sent` | a checked package | `packages::sent(yes=true)` | pick a checked package, then dialog: 1 Phone, 2 Other, 3 No; then an optional note |
| `U` | `/artifact` | active | `artifacts::upload(yes=true)` | form: path; then the uploader dialog as for `u`, its facts the path, the size and `the order status does not change`, and gig-core's warning when no full package has delivered a queued or in-progress order (a Delivery Artifact never replaces the package gate, CONTEXT.md) |
| `e` | `/edit` | an order with `.gig/JOB.md` | `$EDITOR <dev_path>/.gig/JOB.md` | the dashboard suspends and resumes |
| `y` | `/copy` | an order with a link | | copies the latest Short Link (or URL, or Pan Share with its code) to the clipboard; a Folder Copy has no link and is skipped, so an order with nothing else says `/copy needs a link; the order has none` |
| `N` | `/new` | always | `orders::new` with scaffold | form: slug, title, price, type, material path, platform, client words (multi-line), from draft; type is a single select: an order of several types (`gig new --type tool,cv_ml`, SPEC.md) is registered from the CLI; the result line says the next step is grill and lists created files (amber with gig-core's warnings); the new order's Detail opens with every file under `Created files` |
| `D` | `/draft` | always | `drafts::new` | form: slug, title, material path, type |
| `P` | `/promote` | a quote draft | `orders::new` from the draft | the `/new` form with `from_draft` set and the slug fixed |
| `T` | `/theme` | always | config write `tui.theme*` | theme picker (section 7) |
| `,` | `/settings` | always | | Settings view |
| `r` | `/refresh` | always | | reload now |
| `M` | `/mouse` | always | | toggle mouse capture, for native text selection |
| `?` | `/help` | always | | shortcuts panel in the dock; `↑` `↓` `PgUp` `PgDn` scroll it when it overflows, any other key closes it |
| `q` | `/quit` | always | | during an upload: dialog 1 Wait for the upload, 2 Quit anyway (the upload stops); section 6 |

Dialogs: options are numbered; a digit chooses and confirms at once (digits reach the first nine); `↑` `↓` and `Enter` also work; `Esc` is the last option (No or Cancel), except in the quit dialog during an upload, whose last option stops the upload: there `Esc` is 1 Wait. The destructive `/cancel` dialog starts with its last option chosen, so an `Enter` typed ahead from the reason form keeps the order. `/paid` 1 records the price on record with today's date as the dialog shows it (`paid` in gig's words: the client confirmed; `received` is the platform payout, which the dashboard does not record). The uploader dialog names a Folder Copy `Copy into folder:<name>`; with no uploader on offer at all, `/upload` and `/artifact` refuse before it with gig-core's `config` error. The `/sent` note is a one-field form; empty records no note. Forms dock in place of the input box: one row per field; `Tab` / `↓` next, `Shift+Tab` / `↑` previous; `Enter` on the last field or `Ctrl+S` submits; `Enter` on another single-line field moves to the next. Multi-line fields (`/change` description, `/note` text, `/new` client words) are edited in place: there `Enter` starts a new line, so `Ctrl+S` submits; `↑` `↓` move between its lines and leave the field from its first or last line; `Ctrl+E` opens `$EDITOR` with its text (the dashboard suspends and resumes, then asks the terminal for its background again, section 7). Leaving a filled field checks it with gig-core's own parsers and the very rules its services run (`gig_core::input`, one function per input: a slug's form and whether an order or quote draft in the snapshot already holds it, a date, an amount, price or count below zero, a score outside 1..5, an empty title, reason, description or note), so the field shows the words the call would refuse it in; the dashboard itself checks only what a form alone has (text that is not a number yet, an artifact path not typed yet); a refused value, from that check or from the gig-core call, shows the gig-core message under its field and the focus moves there (gig-core's error names the input it refuses, `gig_core::Field`, and each form maps that input to one of its fields; the wording of the message plays no part, and a refusal about no input, such as the order's state, stays on the result line); a check that fails stops the submit before anything is written. `Esc` on a changed form opens a dialog: 1 Discard, 2 Keep editing.

Result lines: each finished action leaves one line in the activity line (`●` green done, red refused, amber warning), replaced by the next result and cleared after 8 s; a key does not clear it. No result blocks input. A refusal reads `<code>: <message>`, code first so a cut line keeps it; a refused form opens again with what was typed, the message under the field it refused. Things to read rather than results (an archive report, the files of a new order, a NOTES.md tail) are not result lines.

## 6. Data and concurrency

- Reads go through gig-core; the view refreshes every `--refresh` seconds, after every action and on `r`.
- Uploads run on a worker thread with its own `Ctx` (its own SQLite connection). The activity line shows the spinner, bytes sent of total from the uploader's progress, and elapsed time; the dashboard stays interactive. One upload at a time: a second request is refused with a result line. On success the result line shows the Short Link (or the Pan Share link and its code) and copies it to the clipboard.
- Cases decided in issue 06:
  - The uploader the dialog chose is built on the UI thread, so a `config` or `secrets` refusal shows at once; the worker opens its own connection and runs `packages::upload` or `artifacts::upload` with `yes`; progress `(bytes, total)` and the result come back over a channel. crossterm 0.29's `poll` cannot be woken from another thread, so while an upload runs the loop wakes at every spinner frame (100 ms) and takes the channel's messages then: a message waits at most one frame.
  - A second request: `/upload` and `/artifact` (key, menu) refuse before their package dialog or path form, in red: `one upload at a time: <package id or file name> has not finished`. The `u upload` hint leaves the `Next` line meanwhile, since a hint never offers what its key would refuse; the menu keeps both commands listed as they are, a refusal being no reason they do not apply.
  - The result line reads `uploaded <package id or file name> · copied · code <code> · order <status>` followed by the link (the Short Link, else the URL; a Pan Share's carries `?pwd=`); the parts come in that order so a short row keeps the first ones, and the code and status appear only for a Pan Share and a package. An artifact names no status; when gig-core warns that the order stays as it is (no full package has delivered it), that warning takes the status's place and the line is amber. A Folder Copy has no link and copies nothing: `copied <package id or file name> into folder:<name> · order <status> · <order slug>/<file>`, the copy's place in the share, so a cut line keeps the file name. A failed upload is a red refusal line, `<code>: <message>`, like any refusal. The view refreshes after either.
  - Clipboard words: `copied` (arboard), `copied via OSC 52` (no system clipboard; the sequence goes to the terminal, which cannot confirm it), and `not copied` when writing OSC 52 fails too: amber after an upload, red for `/copy`. The link stays on the line in every case.
  - Quitting (`q`, `/quit`, `Ctrl+C`, Settings' `q`) while an upload runs opens the dialog `Quit during an upload` with the order as its target: 1 Wait for the upload (the dialog closes, the dashboard runs on), 2 Quit anyway (the upload stops). It starts on 1; `Esc` and a click outside choose 1. A form that was open goes into the dialog and comes back with 1; an open theme picker closes as with `Esc`. `Ctrl+C` with the dialog open keeps it. When the upload ends while the dialog is open, the dialog closes as 1 would.
  - The order of a running upload: `/start`, `/paid`, `/cancel` and `/sent` on it (key, menu, a dialog opened before) refuse in red, `<package id> is uploading; wait for it to finish`. gig-core reads the order and the package again under one write lock when the upload ends, so a change made meanwhile elsewhere (the CLI, an agent) stands: a cancelled or paid order keeps its status, and a package recorded as sent another way keeps that record, the result line in amber saying `<package id> was recorded as sent by <channel> meanwhile; this upload is not recorded: <url>`.
  - Quit anyway ends the process and the upload with it: the package or artifact stays unsent in gig. A Folder Copy cut short leaves a partial file in the share; the next copy of that file is refused (a Folder Copy never overwrites) until the file is removed by hand.
- The dashboard never runs `git` itself, never deletes files, never moves directories, except through the gig-core calls the command table names: `/archive` calls `archive::archive(yes=false)`, which runs `git status` without optional locks (it never writes `.git/index`); `/new` scaffolds the project as `gig new` does (`git init`, `git checkout -B main`); `/promote` moves the draft's samples into `references/draft/` and removes the draft directory, as `gig new --from-draft` does.
- Clipboard: `arboard` (Wayland data control); when unavailable, OSC 52; when both fail the result line says so and shows the link.

## 7. Themes

- `tui.theme = "auto"` (the default) follows the terminal background. The dashboard sends an OSC 11 query and reads the reply straight from the tty (no reply means dark) at three points where crossterm is not reading input: at start, on `r`, and on return from `$EDITOR`. A DA1 query (`CSI c`) follows the OSC 11 one: every terminal answers it, in order, so the wait ends at its reply, on a fast terminal after one round trip and on a slow link (ssh) once the whole reply is in. The wait is capped at 1 s; when the cap ends it, what came of the reply so far is flushed from the tty, and the event loop drops a reply that comes even later (crossterm reads it as Alt+] and the colour's text up to Alt+\\ or Ctrl+G), so a late reply never acts as keys. The reply is dark when the colour's relative luminance is below 0.5. On `r` and after `$EDITOR` no reply keeps the appearance the dashboard has; only the start falls back to dark. A pinned theme is asked too, so choosing `auto` during the session takes the slot of the real background at once. It does not switch by itself while running: crossterm 0.29 drops DEC mode 2031 reports and would turn a stray OSC 11 reply into key events. Dark uses `tui.theme_dark` (default `gig-dark`), light uses `tui.theme_light` (default `gig-light`). Any other value pins one theme.
- `T` opens the theme picker in the dock: built-ins, then user files, a five-swatch strip per row, live preview while moving, `Enter` keeps, `Esc` restores. In auto mode it writes the slot of the current appearance (`theme_dark` or `theme_light`); otherwise `theme`. A picker that writes `theme` (`T` on a pinned theme, the Settings `tui.theme` row) lists `auto` first: the row previews the theme `auto` shows on this terminal, is marked current under auto, and `Enter` on it writes `theme = "auto"`. `c` copies the highlighted built-in to `<config_dir>/themes/<name>-copy.toml` and opens it in `$EDITOR`; on the `auto` row it copies the theme that row shows.
- User theme files and hot reload as before; the file format gains the slot `active` (TUI-DESIGN.md section 14.2).

## 8. Config

`[tui]` keys, all optional: `theme = "auto"`, `theme_dark = "gig-dark"`, `theme_light = "gig-light"`, `icons = true`, `refresh_seconds = 2`, `mouse = true`. Removed: `light`; when present it is ignored and the dashboard shows one amber result line naming it at start (with an unknown theme also to report, both share that line, joined by `·`). Flags override config; env overrides both: `GIG_TUI_THEME`, `GIG_TUI_THEME_DARK`, `GIG_TUI_THEME_LIGHT`, `GIG_TUI_ICONS`, `GIG_TUI_REFRESH_SECONDS`, `GIG_TUI_MOUSE`.

Settings view: schema-driven as before (gig-core's settings schema); editable keys `tui.theme`, `tui.theme_dark`, `tui.theme_light`, `tui.icons`, `tui.refresh_seconds` (0..60), `tui.mouse`, `general.warranty_days` (0..365), `general.default_currency`, `general.default_cut_ratio` (0..1). Every accepted change is written to `config.toml` at once through gig-core with `toml_edit`. The three theme rows open the theme picker for their own key; `tui.theme` accepts `auto` or a theme name, `tui.theme_dark` and `tui.theme_light` a theme name only.

## 9. Mouse

On by default; `M` toggles capture. Click a row: select; double-click: Detail. Wheel: scroll the pane under the pointer. Click a command in the menu, an option in a dialog, a field in a form: same as choosing it by key. Click a link (a result line's too): copy it, with a result line (never opens a browser). Click the unfocused input box: focus it, to filter where the view has a list and to type a command elsewhere. Key hints on the selected row act as their keys. `?` and the view name on the status line act as their keys, with the input box focused too: the click leaves the box as `Enter` does, keeping a filter and dropping a half-typed command. While a dialog, a form or the theme picker is open they rest, so a click never types into a field or moves a form's focus. The wheel over the `/` menu moves its highlight, as over the picker. Click outside the dock while a panel is open: `Esc`. Money: click a bar to select its month. No hover effects, no drag, no context menus.

Targets decided in issue 07: in Detail a click on a package, artifact or link row focuses it and a double-click is `Enter` on it (a click on the link itself copies it); the hints on its `Next` line are buttons. A Money row (the month's or the outstanding table's) is a row like any other: a click selects it, a double-click opens its Detail, which `Esc` leaves for Money; `Enter` still jumps. A double-click on a row while the input box filters opens Detail and leaves the box, keeping the filter, as `Enter` does: Detail's keys are order keys. A theme in the picker: a click highlights it (the screen previews it), a double-click keeps it; the wheel over the picker moves its highlight. "Outside the dock" is above it: the activity and status lines belong to it. There are no popups left, so no popup buttons or scrim.

## 10. Tests

- View models: grouping, sorting, Recent assembly, money aggregation, width-aware truncation of Chinese titles, command availability per order state, fuzzy matching.
- Render tests with ratatui's `TestBackend` for every view and dock state at 60x16, 80x24, 120x36 and 200x50, for every built-in theme: no cell outside the frame, no panic, key texts present.
- Snapshot artifact: `cargo test -p gig-tui --test shots` renders the fixture database at 80x24 and 120x36 in gig-dark and gig-light, every view and dock state, and writes SVG files to `target/tui-shots/`. The same files go into PR descriptions.
- Action tests through gig-core in a temp `GIG_HOME`: each dialog option, each form submit and refusal; uploads through a `folder:` uploader (**Folder Copy**, a real filesystem target) on the worker thread.
- Every harness (actions, uploads, mouse, settings, the snapshot artifact) drives the app's own routing: `UiState::handle_key` or `handle_mouse`, then `App::settle`, which runs the gig-core call and the refresh after it. Only what needs the real terminal, the clipboard or an uploader comes back (`app::Needs`: quit, repaint, `$EDITOR`, a copy, an upload); the test stands in for it. No harness copies the routing or the refresh.
- Theme tests: contrast thresholds over every built-in, chip colours, OSC 11 reply parsing (`rgb:1e1e/1e1e/2e2e` and short forms, BEL and ST terminators), the dark/light split by relative luminance, the timeout path.

## 11. Out of scope

Package building, archive execution, deleting anything, opening a browser, launching agents, inline (non-alternate-screen) rendering, a GUI. CLI human output (ADR 0003) follows this look as TUI-DESIGN.md section 16 prints it (issue 08).
