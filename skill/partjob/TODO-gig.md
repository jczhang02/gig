# TODO-gig

Things that need gig code changes. `/partjob rule` does not edit code; it records them here.

- 2026-10-08 (thermal-video-curve): `gig new --type` accepts several types (for example `tool,cv_ml`) and renders each type's AGENTS section; until then `start` copies the second type's rules by hand.
- 2026-10-12 (retro, patent-value-identification): a full delivery sent with `gig artifact upload` leaves the order `in_progress`. `artifact upload` could take `--kind preview|full`, or warn when an `in_progress` order gets a file and no full package.
- 2026-11-23 (bllc-spreadsheet-io): `gig new` writes the UTC date into JOB.md and QUOTE.md ("Accepted on", decision 1, the first Status line): at 23:52 PST on 2026-11-23 it wrote 2026-11-24. Dates written into project files should use the local date.
- 2026-12-14 (badminton-action-gui): `gig package build` uses `zip = { version = "0.6", default-features = false, features = ["deflate"] }` (`miniz_oxide`), which emits RFC 1951 Dynamic Huffman blocks with 0 active distance codes (`0x05 0x40 ...`) on certain files (7 `WHEEL` metadata files and `torch_cpu.dll`, 8/4028 entries); Windows Explorer's built-in `zipfldr.dll` rejects those blocks with `0x80004005` (`1899/12/30 8:00`) and skips extracting `torch_cpu.dll` when the user clicks Skip. Switch `zip` to `deflate-zlib` / `deflate-zlib-ng` (or upgrade `zip` / `miniz_oxide` with `zipfldr`-compatible distance trees) and use a `>= 1980-01-02` DOS timestamp so `UTC+8` never underflows `1980`. Fixed on branch fix/zip-windows-explorer (uncommitted).
