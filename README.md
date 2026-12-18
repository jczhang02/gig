# gig

Agent-facing store for freelance orders. `gig` records drafts, orders, client
packages, deliveries, payments and archives in a local SQLite file. Agents and
pipes get one JSON document per command; on a terminal the same result prints
as a readable view in the dashboard's look (`--json` after the command forces
JSON, `--no-icons` leaves the Nerd Font icons out, `NO_COLOR` the colours). It
is driven by the `partjob` skill (`skill/partjob/`); JC reads it with `gig ls`,
`gig show`, `gig doctor` or the dashboard (bare `gig`).

- Spec: `docs/v2/SPEC.md`
- Workflow the skill implements: `skill/partjob/references/workflow.md`
- Command cheat sheet for agents: `skill/partjob/references/gig.md`

## Install

Builds with whatever Rust the system provides (tested on 1.94.1); no toolchain pin, no rustup needed.

```bash
git clone https://github.com/jczhang02/gig.git
cd gig
cargo install --locked --path crates/gig-cli
gig version
```

With mise, built from the committed `main` of a local clone (uncommitted changes are not built):

```toml
# ~/.config/mise/config.toml or a conf.d file; /path/to/gig is your clone
"cargo:file:///path/to/gig" = "branch:main"
```

After new commits, rebuild with `mise install -f "cargo:file:///path/to/gig@branch:main"`. A new build migrates the database the first time it runs; `gig backup` first.

Skill:

```bash
mkdir -p ~/.agents/skills ~/.claude/skills
ln -s "$PWD/skill/partjob" ~/.agents/skills/partjob
ln -s ~/.agents/skills/partjob ~/.claude/skills/partjob
```

Zsh completion:

```bash
mkdir -p ~/.local/share/zsh/site-functions
gig completion zsh > ~/.local/share/zsh/site-functions/_gig
```

and in `~/.zshrc`, before `compinit`: `fpath=(~/.local/share/zsh/site-functions $fpath)`.

## Configure

`~/.config/gig/config.toml` (no secrets in it, ever):

```toml
[general]
dev_root = "/home/me/dev/partjobs"
archive_root = "/home/me/Documents/archive/work"
templates_dir = "/home/me/.agents/skills/partjob/templates"
default_cut_ratio = 0.6
default_currency = "CNY"
warranty_days = 15

[delivery]
uploader = "s3:main"          # or "baidupcs" (Baidu Netdisk), "folder:vm", or "" for no upload
link_ttl_seconds = 604800

[delivery.baidupcs]           # optional, for uploader = "baidupcs"
bin = "baidupcs-go"
remote_root = "/gig"

[delivery.folder.vm]          # optional, for uploader = "folder:vm"
path = "/mnt/virtiofs"

[delivery.s3.main]
bucket = "..."
region = "..."
endpoint = "https://..."

[delivery.short_link]
enabled = true
endpoint = "https://go.example/api/links"
```

Secrets go in the environment (`GIG_S3_MAIN_ACCESS_KEY`, `GIG_S3_MAIN_SECRET_KEY`,
`GIG_SHORT_LINK_TOKEN`) or in `~/.config/gig/secrets.toml` with mode 0600:

```toml
[s3.main]
access_key = "..."
secret_key = "..."

[short_link]
token = "..."
```

The `baidupcs` uploader drives the `baidupcs-go` Baidu Netdisk CLI and returns a
share link with the extraction code in it (`pwd` is also printed on its own).
baidupcs-go keeps its own login (`baidupcs-go login -bduss=<BDUSS>
-stoken=<STOKEN>`; uploads need both); gig stores no Baidu credential, and
`gig doctor` reports when no account is logged in. A single upload can pick
another uploader with `--uploader baidupcs` or `--uploader s3:<name>`. While an
upload runs, its progress goes to stderr; stdout stays one JSON document.

The `folder:<name>` uploader (a Folder Copy) copies the package or artifact into
`<path>/<order slug>/` of `[delivery.folder.<name>]`, typically a VM shared
folder, checks the copy by sha256 and never overwrites a file. A preview whose
files are one PDF copies that PDF; anything else copies the zip. The `url` it
returns is the copy's path (no expiry, no extraction code, no short link), and
the package records channel `folder`. A `path` that is not mounted is a `config`
error, also in a dry run.

Every config value can be overridden with `GIG_GENERAL_<KEY>` / `GIG_DELIVERY_<KEY>`;
`GIG_HOME` moves all state under one directory: the database, config and backups,
and the defaults of `dev_root` (`$GIG_HOME/dev`), `archive_root`
(`$GIG_HOME/archive`) and `templates_dir` (`$GIG_HOME/templates`), so a sandbox
never writes under `$HOME` (values set in its config.toml still apply).

## Use

```bash
gig draft new pdf-tool --material /mnt/materials/000123
gig new pdf-tool --title "PDF tool" --price 800 --type tool --from-draft --client-words "accepted, 800"
gig start --order pdf-tool
# ... work; put client files under <project>/delivery/pdf-tool-v1.0.0/
gig package build pdf-tool-v1.0.0 --order pdf-tool --write-manifest
gig package upload pdf-tool-v1.0.0 --order pdf-tool --yes   # or: gig package sent ... --channel phone --yes
gig paid --order pdf-tool
gig scorecard --order pdf-tool --decisions 3 --repeat-questions 0 --cleanups 0 --report-reworks 0 --score 5
# after the warranty (warranty_days, 15 by default), or with --before-warranty-end:
gig archive --order pdf-tool --yes
```

Inside the project directory (`cd "$(gig cd --order pdf-tool --json | jq -r .data.path)"`) `--order` can be left out.

Mixed work takes several types, the main type first: `gig new <slug> ... --type tool,cv_ml`
records `tool` as the order's type and writes each type's section into AGENTS.md
in that order.

Commands that send, delete, move or cancel need `--yes`; without it they print
what they would do and change nothing.

## Dashboard

`gig` with no subcommand, run in a terminal, opens the dashboard, the one human interface (`gig tui` is the same; without a terminal bare `gig` still fails with the usual usage error, so agents see no change); record payments, notes, scorecards, changes; register orders and quote drafts; send packages the agent has built. Three views:

- Orders (home): three money tiles (owed, received this month, received this year), then one list grouped Owed, In warranty, In progress, Queued and Quote drafts, each group with its count and total. Each row shows the slug, a tinted status chip, days in status, price and title. The selected row opens in place: the next action with the keys that apply, up to two packages with their links, the latest JOB.md status entry and the open client questions; a selected quote draft shows its material path and the last line of its NOTES.md. Recent activity (status dates, package sends, check rejections, previews, payouts, notes) fills the rows the list leaves. Under 80 columns or 24 rows the tiles fold into the header line.
- Money: the same tiles, a 12-month chart and the outstanding orders. `←` `→` (or a click on a bar) pick a month and list the orders paid in it under the chart; `Enter` on one of those rows or on an outstanding one goes to that order in Orders (History once it is archived).
- History: every order, archived and cancelled ones included, newest first, with the scorecard score and the warranty end; `f` filters it.

`Enter` on an order opens its Detail, full screen: the next action, the Client Packages, Delivery Artifacts and their links, the latest JOB.md entries, client questions, requirement changes, notes and the scorecard. `↑` `↓` move over the packages, artifacts and links; `Enter` on a package offers what can be done with it (upload, mark sent, copy its link), on a link copies it; the single keys work as in the list; `Esc` goes back to the same row. A quote draft's Detail shows its NOTES.md.

The dashboard is drawn for a Nerd Font (JetBrainsMono Nerd Font Mono); `--no-icons` leaves the glyphs out.

Flags: `--theme <name|auto>` (the dashboard asks the terminal for its background colour at start; `auto`, the default, takes the dark or the light theme by it; a name pins one: `gig-dark`, `gig-light`, `catppuccin-mocha`, `catppuccin-latte`, `tokyonight`, `gruvbox-dark`, `nord`, `dracula`, or a file of your own in `~/.config/gig/themes/<name>.toml`), `--no-icons`, `--refresh <seconds>` (0 turns the timer off), `--mouse` / `--no-mouse`, `--list-themes`.

Keys: `?` shortcuts (a panel in the bottom dock; any key closes it), `q` quit, `r` refresh (also re-reads theme files and asks the terminal for its background again, as the return from `$EDITOR` does), `1`-`3` or `Tab` views, `↑` `↓` select, `Enter` open (an order's or a quote draft's Detail), `D` new quote draft, `P` promote the selected quote draft to an order, `f` filter (types into the input box at the bottom and narrows the list as you type; `Enter` keeps the filter, `Esc` clears it), `/` commands (a menu under the input box lists every command with what it would do to the selected order; typing narrows it by fuzzy match on name and description, `↑` `↓` move, `Tab` completes the name, `Enter` runs the highlighted one; a command that does not apply stays listed, dimmed, with the reason), `Esc` close or clear, `T` theme picker (docked at the bottom, previews on the whole screen; `Enter` keeps the theme in config.toml, under `auto` as `theme_dark` or `theme_light`, whichever the terminal shows, else as `theme`, where the first row, `auto`, goes back to following the terminal; `c` copies a built-in to a theme file and opens it in `$EDITOR`), `,` Settings, `M` mouse on or off for this session (off gives the terminal its own text selection back). Each command has a single key too (`s` start, `p` paid, `x` cancel, `u` upload, `m` mark sent, ...; `?` lists them all); it acts on the selected row (in Money the selected month or outstanding row, in Detail the order shown), and one that does not apply says why in an amber line. Confirmations are numbered dialogs in place of the input box: `/start`, `/paid` (1 records the recorded price paid today, 2 opens the form for another amount or date), `/cancel` (after its reason; it starts on Keep it), `/archive` (the dry-run report; the agent archives), `/sent` (Phone or Other, then an optional note) and the choice of uploader for `/upload` and `/artifact` (the configured one first). A digit chooses and confirms at once, `↑` `↓` and `Enter` also work, `Esc` is the last option. Forms (`$` price, `n` note, `c` change, `k` score, `N` new order, ...) dock there too (a new order opens in Detail with the files it got; its result line says the next step is grill): `Tab` or `↓` moves to the next field, `Enter` on the last field or `Ctrl+S` from any field submits. The multi-line fields (a change's description, a note, a new order's client words) are typed in place, where `Enter` starts a new line and `Ctrl+E` opens the text in `$EDITOR`. Leaving a field checks it with gig-core's parsers; a refused value shows gig-core's message under its field. `Esc` on a form with typed changes asks before dropping them. Theme files are reloaded when they change. Every finished action leaves one line above the input box (green done, red refused with gig-core's code and message, amber warning) for 8 seconds; a refused form comes back as typed, the message under the field it refused. The status line under the input box names the view, the theme and how long ago the data was read.

Settings (`,`) edits theme (`auto` or a theme name, both in its picker), dark theme and light theme (what `auto` uses), icons, refresh (0 to 60 s), mouse, warranty days (0 to 365), currency (a three-letter code such as `CNY`) and cut ratio (0 to 1). Each accepted change is written to config.toml at once, in place, with comments and key order kept; a refused value is explained under its row and nothing is written. `gig config set` checks the same keys the same way. A hand-edited config.toml, a flag or a `GIG_TUI_*` variable is taken as given; the ranges bind only these two writers. `[tui]` in config.toml holds `theme` (default `auto`), `theme_dark` (default `gig-dark`), `theme_light` (default `gig-light`), `icons`, `refresh_seconds` and `mouse`; flags override it and `GIG_TUI_THEME`, `GIG_TUI_THEME_DARK`, `GIG_TUI_THEME_LIGHT`, `GIG_TUI_ICONS`, `GIG_TUI_REFRESH_SECONDS` and `GIG_TUI_MOUSE` override both. The old `light` key is ignored; a config.toml that still has it loads as before, and the dashboard says so in one amber line at start.

Mouse: a click selects a row, a double-click opens its Detail, a key hint on the selected row or in Detail presses its key, the Owed tile selects the first owed order and the other tiles open Money, `?` and the view name on the status line act as their keys, a click on the input box focuses it, a command in the menu runs, a dialog option is chosen, a form field takes the focus, a theme in the picker is previewed (a double-click keeps it), a click above the bottom dock closes whatever is open in it (for a dialog, its last option), a link is copied (never opened), in Detail a click focuses a package, artifact or link and a double-click opens it, the wheel scrolls or moves the list under the pointer, and a Money bar picks that month. Design: `docs/v2/TUI-SPEC.md` and `docs/v2/TUI-DESIGN.md`.

## Package safety

A client package is `delivery/<id>/` (client files only), `delivery/<id>.manifest.toml`
(the allowlist, outside the zip) and `delivery/<id>.zip` whose entries equal the
manifest exactly. `gig package check` refuses hidden files, `..`, absolute paths,
symlinks, unlisted files, key or credential files, and internal directories
(`.gig`, `.git`, `.scratch`, `internal`, `prompts`). Uploads re-check and refuse
a zip that changed since its last check.

## Migrating from v1

```bash
gig config split-secrets --yes         # moves the secret keys into secrets.toml; the rest of config.toml stays as written
gig migrate --from ~/.local/share/gig/gig.db --dry-run
gig migrate --from ~/.local/share/gig/gig.db [--fix-path OLD=NEW]
gig doctor
```

v2 writes `gig-v2.db` and never touches the v1 file.

## Develop

```bash
cargo test --workspace
cargo clippy --workspace --all-targets
cd skill/partjob && python3 -m unittest discover -s tests
```

The pre-commit hook in `scripts/hooks/pre-commit` runs both test suites for staged code or skill changes. Link it once with `ln -s ../../scripts/hooks/pre-commit .git/hooks/pre-commit`.

## License

MIT
