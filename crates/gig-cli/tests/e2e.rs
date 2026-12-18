#[cfg(unix)]
use gig_core::delivery::baidupcs::fake::{self, FakeBaidupcs, Reply};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

// A temp dir, or a fixed one (the printed views' artifact): the paths a
// view prints must not change from run to run.
struct Root {
    path: PathBuf,
    _temp: Option<tempfile::TempDir>,
}

impl Root {
    fn path(&self) -> &Path {
        &self.path
    }
}

// Stable per checkout, so two worktrees never share it.
fn fixed_root(name: &str) -> PathBuf {
    let mut h: u32 = 0x811c_9dc5;
    for b in env!("CARGO_MANIFEST_DIR").bytes() {
        h = (h ^ u32::from(b)).wrapping_mul(0x0100_0193);
    }
    std::env::temp_dir().join(format!("{name}-{h:08x}"))
}

struct Env {
    root: Root,
}

impl Env {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        Self::in_root(Root {
            path: temp.path().to_path_buf(),
            _temp: Some(temp),
        })
    }

    fn fixed(name: &str) -> Self {
        let path = fixed_root(name);
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self::in_root(Root { path, _temp: None })
    }

    fn in_root(root: Root) -> Self {
        let templates = root.path().join("templates");
        fs::create_dir_all(&templates).unwrap();
        fs::write(
            templates.join("NOTES.md.j2"),
            "# {{ slug }}\n\n{{ material_path }}\n",
        )
        .unwrap();
        fs::write(
            templates.join("JOB.md.j2"),
            "# {{ title }}\n\n- slug: {{ slug }}\n- price: {{ currency }} {{ price }}\n{% if draft_notes %}\n## Notes\n\n{{ draft_notes }}{% endif %}\n",
        )
        .unwrap();
        fs::write(
            templates.join("QUOTE.md.j2"),
            "# Quote\n\n{{ currency }} {{ price }} on {{ today }}\n\n> {{ client_words }}\n",
        )
        .unwrap();
        fs::write(templates.join("AGENTS.md.j2"), "# Agents\n").unwrap();
        fs::write(templates.join("AGENTS.tool.md.j2"), "# Agents for tools\n").unwrap();
        fs::write(templates.join("README.md.j2"), "# {{ title }}\n").unwrap();
        fs::write(templates.join("gitignore"), "delivery/\n.venv/\n").unwrap();
        fs::create_dir_all(root.path().join("dev")).unwrap();
        fs::create_dir_all(root.path().join("archive")).unwrap();
        let cfg = format!(
            "[general]\ndev_root = {:?}\narchive_root = {:?}\ntemplates_dir = {:?}\nwarranty_days = 15\n",
            root.path().join("dev"),
            root.path().join("archive"),
            templates
        );
        fs::create_dir_all(root.path().join("config")).unwrap();
        fs::write(root.path().join("config/config.toml"), cfg).unwrap();
        Self { root }
    }

    fn dev(&self) -> PathBuf {
        self.root.path().join("dev")
    }

    fn run_in(&self, cwd: &Path, args: &[&str]) -> (bool, Value) {
        self.run_with(cwd, &[], args)
    }

    fn run_with(&self, cwd: &Path, vars: &[(&str, &str)], args: &[&str]) -> (bool, Value) {
        let out = Command::new(env!("CARGO_BIN_EXE_gig"))
            .args(args)
            .env("GIG_HOME", self.root.path())
            .envs(vars.iter().copied())
            .current_dir(cwd)
            .output()
            .unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
        let v: Value = serde_json::from_str(&text)
            .unwrap_or_else(|e| panic!("not JSON ({e}) for {args:?}: {text}\nstderr: {stderr}"));
        assert_eq!(v["ok"].as_bool().unwrap(), out.status.success(), "{text}");
        (out.status.success(), v)
    }

    fn run(&self, args: &[&str]) -> (bool, Value) {
        self.run_in(self.root.path(), args)
    }

    fn ok(&self, args: &[&str]) -> Value {
        let (ok, v) = self.run(args);
        assert!(ok, "{args:?}: {v}");
        v["data"].clone()
    }

    fn err(&self, args: &[&str]) -> String {
        let (ok, v) = self.run(args);
        assert!(!ok, "{args:?} should fail: {v}");
        v["error"]["code"].as_str().unwrap().to_string()
    }
}

#[test]
fn full_lifecycle_with_phone_delivery() {
    let env = Env::new();

    // draft
    let d = env.ok(&[
        "draft",
        "new",
        "pdf-tool",
        "--title",
        "PDF tool",
        "--material",
        "/mnt/1",
    ]);
    let notes = PathBuf::from(d["notes_path"].as_str().unwrap());
    assert!(notes.is_file());
    fs::write(&notes, "budget 800\n").unwrap();
    assert_eq!(env.ok(&["draft", "ls"]).as_array().unwrap().len(), 1);

    // new from draft
    let created = env.ok(&[
        "new",
        "pdf-tool",
        "--title",
        "PDF tool",
        "--price",
        "800",
        "--type",
        "tool",
        "--from-draft",
        "--client-words",
        "报价 800, 成交",
    ]);
    assert_eq!(created["order"]["status"], "queued");
    assert_eq!(created["order"]["price"], "800.00");
    assert_eq!(created["order"]["material_path"], "/mnt/1");
    let dev = env.dev().join("pdf-tool");
    assert!(fs::read_to_string(dev.join(".gig/JOB.md"))
        .unwrap()
        .contains("budget 800"));
    assert!(fs::read_to_string(dev.join(".gig/QUOTE.md"))
        .unwrap()
        .contains("报价 800"));
    assert_eq!(
        fs::read_to_string(dev.join("AGENTS.md")).unwrap(),
        "# Agents for tools\n"
    );
    assert!(!notes.exists());
    assert!(env.ok(&["draft", "ls"]).as_array().unwrap().is_empty());
    assert_eq!(
        env.err(&["new", "pdf-tool", "--title", "again"]),
        "invalid_input"
    );

    // resolve from cwd
    let (ok, shown) = env.run_in(&dev, &["show"]);
    assert!(ok);
    assert_eq!(shown["data"]["order"]["slug"], "pdf-tool");
    assert_eq!(shown["data"]["next_action"], "start");
    assert_eq!(
        env.ok(&["cd", "pdf-tool"])["path"].as_str().unwrap(),
        dev.to_string_lossy()
    );

    // start, note, change
    assert_eq!(env.ok(&["start", "pdf-tool"])["status"], "in_progress");
    env.ok(&["note", "--order", "pdf-tool", "client wants csv"]);
    let changed = env.ok(&[
        "change",
        "pdf-tool",
        "--desc",
        "csv export",
        "--price-delta",
        "200",
    ]);
    assert_eq!(changed["order"]["price"], "1000.00");

    // package
    let pkg = dev.join("delivery/pdf-tool-v1.0.0");
    fs::create_dir_all(pkg.join("program")).unwrap();
    fs::write(pkg.join("manual.pdf"), "pdf").unwrap();
    fs::write(pkg.join("program/tool.exe"), "exe").unwrap();
    assert_eq!(
        env.err(&[
            "package",
            "upload",
            "pdf-tool-v1.0.0",
            "--order",
            "pdf-tool",
            "--yes"
        ]),
        "needs_check"
    );
    let built = env.ok(&[
        "package",
        "build",
        "pdf-tool-v1.0.0",
        "--order",
        "pdf-tool",
        "--write-manifest",
    ]);
    assert_eq!(built["package"]["status"], "checked");
    assert_eq!(built["files"].as_array().unwrap().len(), 2);
    assert!(dev.join("delivery/pdf-tool-v1.0.0.zip").is_file());
    assert!(dev.join("delivery/pdf-tool-v1.0.0.manifest.toml").is_file());

    // planted secret is rejected and counted
    fs::write(pkg.join("id_rsa"), "k").unwrap();
    assert_eq!(
        env.err(&["package", "check", "pdf-tool-v1.0.0", "--order", "pdf-tool"]),
        "unsafe_package"
    );
    fs::remove_file(pkg.join("id_rsa")).unwrap();
    env.ok(&["package", "check", "pdf-tool-v1.0.0", "--order", "pdf-tool"]);

    // sent by phone: dry run first
    let dry = env.ok(&[
        "package",
        "sent",
        "pdf-tool-v1.0.0",
        "--order",
        "pdf-tool",
        "--channel",
        "phone",
    ]);
    assert_eq!(dry["dry_run"], true);
    assert_eq!(dry["order_status"], "in_progress");
    let sent = env.ok(&[
        "package",
        "sent",
        "pdf-tool-v1.0.0",
        "--order",
        "pdf-tool",
        "--channel",
        "phone",
        "--yes",
    ]);
    assert_eq!(sent["package"]["status"], "sent");
    assert_eq!(sent["order_status"], "delivered");

    // ls shows unpaid
    let ls = env.ok(&["ls"]);
    let row = &ls["orders"][0];
    assert_eq!(row["unpaid"], true);
    assert_eq!(row["next_action"], "await client confirmation");

    // paid, scorecard, archive
    let paid = env.ok(&["paid", "pdf-tool", "--date", "2026-01-01"]);
    assert_eq!(paid["warranty_until"], "2026-01-16");
    assert!(paid["received_at"].is_null());
    let sc = env.ok(&[
        "scorecard",
        "pdf-tool",
        "--decisions",
        "2",
        "--repeat-questions",
        "0",
        "--cleanups",
        "0",
        "--report-reworks",
        "0",
        "--score",
        "5",
    ]);
    assert_eq!(sc["check_rejections"], 1);
    let preview = env.ok(&["archive", "pdf-tool"]);
    assert_eq!(preview["dry_run"], true);
    assert!(
        preview["blockers"].as_array().unwrap().is_empty(),
        "{preview}"
    );
    assert_eq!(
        preview["warnings"].as_array().unwrap().len(),
        1,
        "{preview}"
    );
    let archived = env.ok(&["archive", "pdf-tool", "--yes"]);
    assert_eq!(archived["order"]["status"], "archived");
    assert!(env
        .root
        .path()
        .join("archive/pdf-tool/.gig/JOB.md")
        .is_file());
    assert!(!dev.exists());
    // archived but not paid out yet: still in the default list
    let ls = env.ok(&["ls"]);
    assert_eq!(ls["orders"].as_array().unwrap().len(), 1);
    assert_eq!(ls["orders"][0]["awaiting_payout"], true);
    assert_eq!(env.ok(&["show", "pdf-tool"])["awaiting_payout"], true);
    let got = env.ok(&["paid", "pdf-tool", "--received", "2026-02-01"]);
    assert_eq!(got["received_at"], "2026-02-01");
    assert_eq!(got["paid_at"], "2026-01-01");
    assert_eq!(
        env.err(&["paid", "pdf-tool", "--received", "2026-02-02"]),
        "invalid_state"
    );
    assert!(env.ok(&["ls"])["orders"].as_array().unwrap().is_empty());
    assert_eq!(
        env.ok(&["ls", "--all"])["orders"].as_array().unwrap().len(),
        1
    );
}

#[test]
fn paid_refuses_in_progress_and_takes_received_and_warranty_start() {
    let env = Env::new();
    env.ok(&["new", "pay", "--title", "Pay", "--price", "800"]);
    env.ok(&["start", "pay"]);
    assert_eq!(env.err(&["paid", "pay"]), "invalid_state");
    assert_eq!(
        env.err(&["paid", "pay", "--received", "2026-01-05"]),
        "invalid_state"
    );
    // a delivered order: same-day payout with the confirmation
    let dev = env.dev().join("same");
    fs::create_dir_all(dev.join(".gig")).unwrap();
    env.ok(&[
        "new",
        "same",
        "--title",
        "Same",
        "--price",
        "800",
        "--adopt",
        "--status",
        "delivered",
    ]);
    let r = env.ok(&[
        "paid",
        "same",
        "--date",
        "2026-01-01",
        "--received",
        "2026-01-01",
        "--warranty-start",
        "2025-12-20",
    ]);
    assert_eq!(r["status"], "paid");
    assert_eq!(r["received_at"], "2026-01-01");
    assert_eq!(r["warranty_until"], "2026-01-04");
    let shown = env.ok(&["show", "same"]);
    assert_eq!(shown["awaiting_payout"], false);
    // moving the warranty of a paid order leaves the payout alone
    let r = env.ok(&["paid", "same", "--warranty-start", "2026-01-10"]);
    assert_eq!(r["warranty_until"], "2026-01-25");
    assert_eq!(r["received_at"], "2026-01-01");
    assert_eq!(env.err(&["paid", "same"]), "invalid_state");
}

// A config with no [general] roots: GIG_HOME alone must keep every write
// out of $HOME.
#[test]
fn gig_home_moves_the_project_roots_too() {
    let root = tempfile::tempdir().unwrap();
    let (home, sandbox) = (root.path().join("home"), root.path().join("gig"));
    fs::create_dir_all(&home).unwrap();
    let get = |args: &[&str]| -> Value {
        let out = Command::new(env!("CARGO_BIN_EXE_gig"))
            .args(args)
            .env("HOME", &home)
            .env("GIG_HOME", &sandbox)
            .env_remove("GIG_GENERAL_DEV_ROOT")
            .env_remove("GIG_GENERAL_ARCHIVE_ROOT")
            .env_remove("GIG_GENERAL_TEMPLATES_DIR")
            .env_remove("GIG_GENERAL_DRAFTS_DIR")
            .output()
            .unwrap();
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        v["data"].clone()
    };
    let general = get(&["config", "get", "general"])["value"].clone();
    let under = |key: &str, rest: &str| {
        assert_eq!(
            general[key].as_str().unwrap(),
            sandbox.join(rest).to_str().unwrap(),
            "{general}"
        );
    };
    under("dev_root", "dev");
    under("archive_root", "archive");
    under("templates_dir", "templates");
    let drafts = get(&["config", "path"])["drafts_dir"].clone();
    assert_eq!(
        drafts.as_str().unwrap(),
        sandbox.join("dev/.drafts").to_str().unwrap()
    );
    fs::create_dir_all(sandbox.join("templates")).unwrap();
    fs::write(sandbox.join("templates/NOTES.md.j2"), "# {{ slug }}\n").unwrap();
    get(&["draft", "new", "boxed"]);
    assert!(sandbox.join("dev/.drafts/boxed").is_dir());
    assert_eq!(
        fs::read_dir(&home).unwrap().count(),
        0,
        "nothing under HOME"
    );
}

#[test]
fn a_closed_pipe_is_no_panic() {
    let env = Env::new();
    env.ok(&[
        "new",
        "pipe",
        "--title",
        "Pipe",
        "--price",
        "800",
        "--no-scaffold",
    ]);
    for args in [&["ls", "--json"][..], &["show", "pipe"][..], &["nope"][..]] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_gig"))
            .args(args)
            .env("GIG_HOME", env.root.path())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        drop(child.stdout.take());
        let out = child.wait_with_output().unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!stderr.contains("panicked"), "{args:?}: {stderr}");
        assert_ne!(out.status.code(), Some(101), "{args:?}");
    }
}

// UTC+14 and UTC-11: at any instant at least one of them is on another
// calendar day than UTC, so this catches a UTC date whenever it runs.
#[test]
fn calendar_dates_are_the_local_day() {
    for zone in ["Pacific/Kiritimati", "Pacific/Pago_Pago"] {
        let env = Env::new();
        let today = gig_core::clock::Zone::named(zone).unwrap().today();
        let vars = [("TZ", zone)];
        let ok = |args: &[&str]| {
            let (ok, v) = env.run_with(env.root.path(), &vars, args);
            assert!(ok, "{args:?}: {v}");
            v["data"].clone()
        };
        let listed = ok(&["ls"]);
        assert_eq!(listed["today"], today.as_str(), "{zone}");
        ok(&["new", "tz", "--title", "Zone", "--price", "800"]);
        let quote = fs::read_to_string(env.dev().join("tz/.gig/QUOTE.md")).unwrap();
        assert!(quote.contains(&format!("on {today}")), "{zone}: {quote}");
        ok(&["start", "tz"]);
        let dev = env.dev().join("tzd");
        fs::create_dir_all(dev.join(".gig")).unwrap();
        ok(&[
            "new",
            "tzd",
            "--title",
            "Zone",
            "--price",
            "800",
            "--adopt",
            "--status",
            "delivered",
        ]);
        let paid = ok(&["paid", "tzd"]);
        assert_eq!(paid["paid_at"], today.as_str(), "{zone}");
        let until = gig_core::clock::date_plus_days(&today, 15).unwrap();
        assert_eq!(paid["warranty_until"], until.as_str(), "{zone}");
        let rows = ok(&["ls"]);
        let row = rows["orders"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["slug"] == "tzd")
            .unwrap()
            .clone();
        assert_eq!(row["days_in_status"], 0, "{zone}: {row}");
        assert_eq!(
            row["next_action"],
            format!("warranty until {until}").as_str()
        );
    }
}

#[test]
fn yes_gates_and_error_envelope() {
    let env = Env::new();
    env.ok(&["draft", "new", "x"]);
    let dry = env.ok(&["draft", "drop", "x", "--reason", "no"]);
    assert_eq!(dry["dry_run"], true);
    assert_eq!(env.ok(&["draft", "ls"]).as_array().unwrap().len(), 1);
    env.ok(&["draft", "drop", "x", "--reason", "no", "--yes"]);
    assert_eq!(env.err(&["show", "nope"]), "not_found");
    assert_eq!(
        env.err(&["new", "Bad Slug", "--title", "t"]),
        "invalid_input"
    );
    assert_eq!(
        env.err(&["new", "p", "--title", "t", "--price", "8.123"]),
        "invalid_input"
    );
    env.ok(&["new", "p", "--title", "t"]);
    assert_eq!(env.err(&["paid", "p"]), "invalid_state");
    let c = env.ok(&["cancel", "p", "--reason", "gone"]);
    assert_eq!(c["dry_run"], true);
    assert_eq!(
        env.ok(&["cancel", "p", "--reason", "gone", "--yes"])["order"]["status"],
        "cancelled"
    );
    let (ok, v) = env.run(&["show", "p"]);
    assert!(ok);
    assert_eq!(v["command"], "show");
    assert!(v["warnings"].as_array().unwrap().is_empty());
    // delete rehearses like the others.
    let dry = env.ok(&["delete", "p"]);
    assert_eq!(dry["dry_run"], true, "{dry}");
    assert_eq!(dry["order"]["slug"], "p");
    assert_eq!(dry["would_delete"], "order row");
    env.ok(&["show", "p"]);
    let gone = env.ok(&["delete", "p", "--yes"]);
    assert_eq!(gone["dry_run"], false);
    assert_eq!(env.err(&["show", "p"]), "not_found");
}

// Written out by hand: agents parse this envelope, so a change of key
// order, spacing or wording would break them even where the code stays.
fn refusal_text(command: &str, code: &str, message: &str) -> String {
    let message = serde_json::to_string(message).unwrap();
    format!(
        "{{\n  \"command\": \"{command}\",\n  \"error\": {{\n    \"code\": \"{code}\",\n    \"message\": {message}\n  }},\n  \"ok\": false\n}}\n"
    )
}

// The refusals the dashboard shows under a form field carry that field
// inside gig-core; the CLI prints them as it did before they did.
#[test]
fn refusals_print_the_same_json_envelope_byte_for_byte() {
    let env = Env::new();
    env.ok(&["new", "p", "--title", "t", "--price", "800"]);
    env.ok(&["new", "np", "--title", "t"]);
    fs::create_dir_all(env.dev().join("taken")).unwrap();
    let folder = env.root.path().join("a-folder");
    fs::create_dir_all(&folder).unwrap();
    let missing = env.root.path().join("missing.pdf");
    let folder_s = folder.display().to_string();
    let missing_s = missing.display().to_string();
    let slug_rule =
        "1-64 lowercase ASCII letters, digits, '-', '_' or '.', starting with a letter or digit";
    let cases: Vec<(Vec<&str>, String)> = vec![
        (
            vec!["new", "Bad Slug", "--title", "t"],
            refusal_text(
                "new",
                "invalid_input",
                &format!("invalid input: invalid slug \"Bad Slug\": {slug_rule}"),
            ),
        ),
        (
            vec!["new", "blank", "--title", "  "],
            refusal_text("new", "invalid_input", "invalid input: title is empty"),
        ),
        (
            vec!["new", "taken", "--title", "t"],
            refusal_text(
                "new",
                "invalid_input",
                &format!(
                    "invalid input: {} already exists; pass --adopt to register it as is",
                    env.dev().join("taken").display()
                ),
            ),
        ),
        (
            vec!["new", "ghost", "--title", "t", "--from-draft"],
            refusal_text("new", "not_found", "not found: draft ghost"),
        ),
        (
            vec!["price", "p", "--amount=-5", "--reason", "x"],
            refusal_text(
                "price",
                "invalid_input",
                "invalid input: price must not be negative",
            ),
        ),
        (
            vec!["price", "p", "--amount", "900", "--reason", " "],
            refusal_text("price", "invalid_input", "invalid input: reason is empty"),
        ),
        (
            vec!["change", "p", "--desc", " "],
            refusal_text(
                "change",
                "invalid_input",
                "invalid input: description is empty",
            ),
        ),
        (
            vec!["change", "p", "--desc", "x", "--price-delta=-900"],
            refusal_text(
                "change",
                "invalid_input",
                "invalid input: price must not be negative",
            ),
        ),
        (
            vec!["change", "np", "--desc", "x", "--price-delta", "5"],
            refusal_text(
                "change",
                "invalid_input",
                "invalid input: np has no price to change; set one with gig price first",
            ),
        ),
        (
            vec!["note", "--order", "p", " "],
            refusal_text("note", "invalid_input", "invalid input: note is empty"),
        ),
        (
            vec![
                "scorecard",
                "p",
                "--decisions=-1",
                "--repeat-questions",
                "0",
                "--cleanups",
                "0",
                "--report-reworks",
                "0",
                "--score",
                "3",
            ],
            refusal_text(
                "scorecard",
                "invalid_input",
                "invalid input: decisions must not be negative",
            ),
        ),
        (
            vec![
                "scorecard",
                "p",
                "--decisions",
                "0",
                "--repeat-questions",
                "0",
                "--cleanups",
                "0",
                "--report-reworks",
                "0",
                "--score",
                "7",
            ],
            refusal_text(
                "scorecard",
                "invalid_input",
                "invalid input: score must be 1..5",
            ),
        ),
        (
            vec!["cancel", "p", "--reason", " "],
            refusal_text("cancel", "invalid_input", "invalid input: reason is empty"),
        ),
        (
            vec!["paid", "p", "--amount=-5"],
            refusal_text(
                "paid",
                "invalid_input",
                "invalid input: amount must not be negative",
            ),
        ),
        (
            vec!["artifact", "upload", "--order", "p", &folder_s],
            refusal_text(
                "artifact upload",
                "unsafe_package",
                &format!("unsafe package: {folder_s} is not a regular file"),
            ),
        ),
        (
            vec!["artifact", "upload", "--order", "p", &missing_s],
            refusal_text(
                "artifact upload",
                "io",
                &format!(
                    "path {missing_s} is not accessible: No such file or directory (os error 2)"
                ),
            ),
        ),
        (
            vec!["draft", "new", "p"],
            refusal_text(
                "draft new",
                "invalid_input",
                "invalid input: an order named p already exists",
            ),
        ),
        (
            vec!["show", "nope"],
            refusal_text("show", "not_found", "not found: order \"nope\""),
        ),
    ];
    for (args, want) in cases {
        let out = Command::new(env!("CARGO_BIN_EXE_gig"))
            .args(&args)
            .env("GIG_HOME", env.root.path())
            .current_dir(env.root.path())
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        assert_eq!(String::from_utf8(out.stdout).unwrap(), want, "{args:?}");
        assert!(out.stderr.is_empty(), "{args:?}");
    }
}

#[test]
fn adopt_registers_without_touching_files() {
    let env = Env::new();
    let dev = env.dev().join("existing");
    fs::create_dir_all(dev.join(".gig")).unwrap();
    fs::write(dev.join(".gig/JOB.md"), "keep").unwrap();
    assert_eq!(
        env.err(&["new", "existing", "--title", "E"]),
        "invalid_input"
    );
    let (ok, v) = env.run(&[
        "new",
        "existing",
        "--title",
        "E",
        "--price",
        "800",
        "--adopt",
        "--status",
        "in_progress",
    ]);
    assert!(ok, "{v}");
    assert_eq!(v["data"]["order"]["status"], "in_progress");
    assert!(v["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|w| w.as_str().unwrap().contains("QUOTE.md")));
    assert_eq!(fs::read_to_string(dev.join(".gig/JOB.md")).unwrap(), "keep");
    assert!(!dev.join("README.md").exists());
}

#[test]
fn config_set_edits_the_file_in_place() {
    let env = Env::new();
    let cfg = env.root.path().join("config/config.toml");
    let before = format!("# hand-written\n{}", fs::read_to_string(&cfg).unwrap())
        .replace("warranty_days = 15", "warranty_days = 15 # days");
    fs::write(&cfg, &before).unwrap();
    let v = env.ok(&["config", "set", "general.warranty_days", "30"]);
    assert_eq!(
        v,
        serde_json::json!({ "key": "general.warranty_days", "value": 30 })
    );
    assert_eq!(
        fs::read_to_string(&cfg).unwrap(),
        before.replace("= 15 #", "= 30 #")
    );
    let v = env.ok(&["config", "set", "tui.mouse", "false"]);
    assert_eq!(v, serde_json::json!({ "key": "tui.mouse", "value": false }));
    assert!(fs::read_to_string(&cfg)
        .unwrap()
        .ends_with("\n[tui]\nmouse = false\n"));
    // Schema ranges apply to the CLI too; a refusal writes nothing.
    let after = fs::read_to_string(&cfg).unwrap();
    assert_eq!(
        env.err(&["config", "set", "tui.refresh_seconds", "90"]),
        "invalid_input"
    );
    assert_eq!(fs::read_to_string(&cfg).unwrap(), after);
}

#[test]
fn an_old_config_with_tui_light_still_works() {
    let env = Env::new();
    let cfg = env.root.path().join("config/config.toml");
    let text = format!(
        "{}\n[tui]\nlight = true\n",
        fs::read_to_string(&cfg).unwrap()
    );
    fs::write(&cfg, &text).unwrap();
    assert!(env.ok(&["ls"])["orders"].is_array());
    let tui = &env.ok(&["config", "show"])["tui"];
    assert_eq!(tui["theme"], "auto", "{tui}");
    assert_eq!(tui["theme_dark"], "gig-dark", "{tui}");
    assert_eq!(tui["theme_light"], "gig-light", "{tui}");
    assert_eq!(tui["light"], true, "{tui}");
    let v = env.ok(&["config", "set", "tui.theme_light", "catppuccin-latte"]);
    assert_eq!(
        v,
        serde_json::json!({ "key": "tui.theme_light", "value": "catppuccin-latte" })
    );
    assert_eq!(
        env.err(&["config", "set", "tui.theme_dark", "auto"]),
        "invalid_input"
    );
    // The removed key is refused by name, whatever the file holds.
    let (_, v) = env.run(&["config", "set", "tui.light", "false"]);
    assert_eq!(v["error"]["code"], "invalid_input", "{v}");
    let msg = v["error"]["message"].as_str().unwrap();
    assert!(msg.contains("tui.light was removed"), "{msg}");
    assert_eq!(
        fs::read_to_string(&cfg).unwrap(),
        format!("{text}theme_light = \"catppuccin-latte\"\n")
    );
    let fresh = Env::new();
    let (_, v) = fresh.run(&["config", "set", "tui.light", "true"]);
    assert!(
        v["error"]["message"]
            .as_str()
            .unwrap()
            .contains("tui.light was removed"),
        "{v}"
    );
}

#[test]
fn config_and_doctor() {
    let env = Env::new();
    let p = env.ok(&["config", "path"]);
    assert!(p["db_file"].as_str().unwrap().ends_with("gig-v2.db"));
    env.ok(&["config", "set", "general.warranty_days", "20"]);
    assert_eq!(
        env.ok(&["config", "get", "general.warranty_days"])["value"],
        20
    );
    assert_eq!(
        env.err(&["config", "set", "delivery.s3.x.access_key", "k"]),
        "secrets"
    );
    let (ok, v) = env.run(&["doctor"]);
    assert!(ok);
    assert!(v["data"]["problems"].as_array().unwrap().is_empty(), "{v}");
    env.ok(&["new", "d", "--title", "D"]);
    fs::remove_dir_all(env.dev().join("d")).unwrap();
    let (_, v) = env.run(&["doctor"]);
    assert!(v["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|w| w.as_str().unwrap().contains("missing")));
}

#[test]
fn split_secrets_works_on_a_v1_config() {
    let env = Env::new();
    let cfg = env.root.path().join("config/config.toml");
    let v1 = format!(
        "[general]\ndev_root = {:?}\n[delivery]\ndefault_uploader = \"s3:bj\"\n[delivery.s3.bj]\nbucket = \"b\"\nregion = \"r\"\nendpoint = \"https://x\"\naccess_key = \"AKDUMMY\"\nsecret_key = \"SKDUMMY\"\n[delivery.short_link]\nenabled = true\nendpoint = \"https://go.example/api\"\ntoken = \"TOKDUMMY\"\n",
        env.dev()
    );
    fs::write(&cfg, v1).unwrap();
    assert_eq!(env.err(&["config", "get", "general.dev_root"]), "secrets");
    assert_eq!(env.err(&["migrate", "--dry-run"]), "secrets");
    let dry = env.ok(&["config", "split-secrets"]);
    assert_eq!(dry["dry_run"], true);
    assert_eq!(dry["moved"].as_array().unwrap().len(), 3);
    let done = env.ok(&["config", "split-secrets", "--yes"]);
    assert_eq!(done["dry_run"], false);
    let text = fs::read_to_string(&cfg).unwrap();
    assert!(!text.contains("AKDUMMY") && !text.contains("TOKDUMMY"));
    assert!(env.root.path().join("config/config.toml.v1").is_file());
    let secrets = env.root.path().join("config/secrets.toml");
    assert!(fs::read_to_string(&secrets).unwrap().contains("SKDUMMY"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&secrets).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    assert_eq!(
        env.ok(&["config", "get", "delivery.uploader"])["value"],
        "s3:bj"
    );
    let (ok, v) = env.run(&["doctor"]);
    assert!(ok, "{v}");
}

#[test]
fn migrate_dry_run_reports_without_writing() {
    let env = Env::new();
    let old = env.root.path().join("data/gig.db");
    fs::create_dir_all(old.parent().unwrap()).unwrap();
    let conn = rusqlite_open(&old);
    conn.execute_batch(include_str!("../../gig-core/tests/fixtures/v1/schema.sql"))
        .unwrap();
    conn.execute_batch(
        "INSERT INTO orders (id, slug, title, status, quoted_price, final_price, my_cut_ratio, currency, created_at, paid_at) VALUES (7, 'legacy', 'Legacy', 'paid', 50000, 50000, 0.6, 'CNY', 1775606400, 1776256502);",
    )
    .unwrap();
    drop(conn);
    let r = env.ok(&["migrate", "--dry-run"]);
    assert_eq!(r["orders"][0]["slug"], "legacy");
    assert_eq!(r["orders"][0]["warranty_until"], "2026-04-30");
    assert!(!env.root.path().join("data/gig-v2.db").exists());
    let r = env.ok(&["migrate"]);
    assert_eq!(r["counts"]["v2.orders"], 1);
    assert_eq!(env.ok(&["show", "legacy"])["order"]["legacy_id"], 7);
    assert_eq!(env.err(&["migrate"]), "invalid_input");
}

fn rusqlite_open(p: &Path) -> rusqlite::Connection {
    rusqlite::Connection::open(p).unwrap()
}

#[test]
fn list_themes_needs_no_database_and_shows_user_files() {
    let root = tempfile::tempdir().unwrap();
    let run = || {
        Command::new(env!("CARGO_BIN_EXE_gig"))
            .arg("--list-themes")
            .env("GIG_HOME", root.path())
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap()
    };
    let out = run();
    assert!(out.status.success());
    let names = String::from_utf8(out.stdout).unwrap();
    assert_eq!(
        names.lines().collect::<Vec<_>>(),
        [
            "gig-dark",
            "gig-light",
            "catppuccin-mocha",
            "catppuccin-latte",
            "tokyonight",
            "gruvbox-dark",
            "nord",
            "dracula"
        ]
    );
    assert!(!root.path().join("data").exists(), "no database created");

    let themes = root.path().join("config/themes");
    fs::create_dir_all(&themes).unwrap();
    fs::write(themes.join("broken.toml"), "bg = \"#000000\"\n").unwrap();
    fs::write(themes.join("Bad_Name.toml"), "").unwrap();
    let out = run();
    assert!(out.status.success());
    assert_eq!(String::from_utf8(out.stdout).unwrap().lines().count(), 8);
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(err.starts_with("gig: theme "), "{err}");
    assert!(
        err.contains("broken.toml: missing key \"surface\""),
        "{err}"
    );
    assert!(
        err.contains("Bad_Name.toml: file name must be lowercase letters, digits and -"),
        "{err}"
    );

    let out = Command::new(env!("CARGO_BIN_EXE_gig"))
        .args(["tui", "--list-themes"])
        .env("GIG_HOME", root.path())
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(String::from_utf8(out.stdout)
        .unwrap()
        .starts_with("gig-dark\n"));
}

#[test]
fn dashboard_errors_name_the_command_as_typed() {
    let root = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_gig"))
            .args(args)
            .env("GIG_HOME", root.path())
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .output()
            .unwrap();
        (out.status.code(), String::from_utf8(out.stderr).unwrap())
    };
    // No terminal: `gig tui` fails to enter raw mode.
    let (code, err) = run(&["tui"]);
    assert_eq!(code, Some(1));
    assert!(err.starts_with("gig tui: "), "{err}");
}

#[test]
fn bare_gig_without_a_terminal_still_requires_a_command() {
    let root = tempfile::tempdir().unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_gig"))
        .env("GIG_HOME", root.path())
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(err.contains("Usage: gig <COMMAND>"), "{err}");
    assert!(!err.contains("--theme"), "{err}");
}

#[test]
fn config_show_prints_the_whole_effective_config() {
    let env = Env::new();
    env.ok(&["config", "set", "delivery.folder.vm.path", "/tmp"]);
    let d = env.ok(&["config", "show"]);
    assert_eq!(d["delivery"]["folder"]["vm"]["path"], "/tmp", "{d}");
    // Defaults show too, so the output is what gig actually uses.
    assert!(d["general"]["default_cut_ratio"].is_number(), "{d}");
}

#[test]
fn json_flag_is_accepted_after_the_command() {
    let env = Env::new();
    // Off a terminal the envelope is the default; `--json` keeps it.
    assert!(env.ok(&["ls"])["orders"].is_array());
    assert!(env.ok(&["ls", "--json"])["orders"].is_array());
    assert!(env.ok(&["draft", "ls", "--json"]).is_array());
}

// The default `s3:hk` has no keys, so only an upload that picked baidupcs
// can succeed; short links are on, so a null short_url shows that baidupcs
// skips them.
#[cfg(unix)]
fn order_with_fake_baidupcs(env: &Env) -> (tempfile::TempDir, FakeBaidupcs) {
    let bin_dir = tempfile::tempdir().unwrap();
    let fake = FakeBaidupcs::install(bin_dir.path()).unwrap();
    let cfg = env.root.path().join("config/config.toml");
    let mut text = fs::read_to_string(&cfg).unwrap();
    text.push_str(&format!(
        "[delivery]\nuploader = \"s3:hk\"\n[delivery.s3.hk]\nbucket = \"b\"\nregion = \"r\"\nendpoint = \"https://s3.example.test\"\n[delivery.short_link]\nenabled = true\nendpoint = \"https://go.example.test/api\"\n[delivery.baidupcs]\nbin = {:?}\n",
        fake.bin()
    ));
    fs::write(&cfg, text).unwrap();
    env.ok(&["new", "up", "--title", "Up"]);
    env.ok(&["start", "up"]);
    let pkg = env.dev().join("up/delivery/up-v1");
    fs::create_dir_all(&pkg).unwrap();
    fs::write(pkg.join("manual.pdf"), "pdf").unwrap();
    env.ok(&[
        "package",
        "build",
        "up-v1",
        "--order",
        "up",
        "--write-manifest",
    ]);
    (bin_dir, fake)
}

// The uploader compares the remote size `meta` reports with the local one,
// and a dry run names that size.
#[cfg(unix)]
fn meta_matches(env: &Env, fake: &FakeBaidupcs, args: &[&str]) {
    let size = env.ok(args)["size"].as_u64().unwrap();
    fake.reply("meta", Reply::meta(size)).unwrap();
}

#[cfg(unix)]
#[test]
fn package_upload_picks_the_uploader() {
    let env = Env::new();
    let (_bin_dir, pcs) = order_with_fake_baidupcs(&env);
    let up = ["package", "upload", "up-v1", "--order", "up"];
    let with = |extra: &[&'static str]| [&up[..], extra].concat();

    // Dry runs name the uploader and run nothing.
    assert_eq!(env.ok(&up)["uploader"], "s3:hk");
    let dry = env.ok(&with(&["--uploader", "baidupcs"]));
    assert_eq!(dry["uploader"], "baidupcs");
    assert_eq!(dry["dry_run"], true);
    assert!(pcs.calls().is_empty());

    // Unknown names are config errors; the S3 default still needs its keys.
    assert_eq!(env.err(&with(&["--uploader", "nope", "--yes"])), "config");
    assert_eq!(env.err(&with(&["--yes"])), "secrets");

    // baidupcs: channel pan, no short link even with short links enabled.
    meta_matches(&env, &pcs, &up);
    let sent = env.ok(&with(&["--uploader", "baidupcs", "--yes"]));
    assert_eq!(sent["package"]["status"], "sent");
    assert_eq!(sent["package"]["channel"], "pan");
    assert_eq!(sent["package"]["uploader"], "baidupcs");
    assert_eq!(sent["package"]["short_url"], Value::Null);
    assert_eq!(sent["short_url"], Value::Null);
    assert_eq!(sent["uploader"], "baidupcs");
    assert_eq!(sent["pwd"], fake::PWD);
    assert_eq!(
        sent["url"].as_str().unwrap(),
        format!("{}?pwd={}", fake::LINK, fake::PWD)
    );
    assert_eq!(sent["order_status"], "delivered");
    assert!(pcs
        .calls()
        .iter()
        .any(|c| c.starts_with("upload ") && c.contains(" /gig/up/up-v1/")));
}

#[cfg(unix)]
#[test]
fn artifact_upload_picks_the_uploader() {
    let env = Env::new();
    let (_bin_dir, pcs) = order_with_fake_baidupcs(&env);
    let file = env.root.path().join("demo.mp4");
    fs::write(&file, "video").unwrap();
    let file = file.to_string_lossy().into_owned();
    let up = ["artifact", "upload", "--order", "up", file.as_str()];
    let with = |extra: &[&'static str]| [&up[..], extra].concat();

    assert_eq!(env.ok(&up)["uploader"], "s3:hk");
    assert_eq!(
        env.ok(&with(&["--uploader", "baidupcs"]))["uploader"],
        "baidupcs"
    );
    assert!(pcs.calls().is_empty());
    assert_eq!(env.err(&with(&["--uploader", "nope", "--yes"])), "config");
    assert_eq!(env.err(&with(&["--yes"])), "secrets");

    meta_matches(&env, &pcs, &up);
    let d = env.ok(&with(&["--uploader", "baidupcs", "--yes"]));
    assert_eq!(d["artifact"]["uploader"], "baidupcs");
    assert_eq!(d["artifact"]["short_url"], Value::Null);
    assert_eq!(d["short_url"], Value::Null);
    assert_eq!(d["uploader"], "baidupcs");
    assert_eq!(d["pwd"], fake::PWD);
    assert!(pcs
        .calls()
        .iter()
        .any(|c| c.starts_with("upload ") && c.contains(" /gig/up/artifacts/")));
}

fn order_with_folder(env: &Env) -> PathBuf {
    let share = env.root.path().join("virtiofs");
    fs::create_dir(&share).unwrap();
    let cfg = env.root.path().join("config/config.toml");
    let mut text = fs::read_to_string(&cfg).unwrap();
    text.push_str(&format!(
        "[delivery]\nuploader = \"folder:vm\"\n[delivery.short_link]\nenabled = true\nendpoint = \"https://go.example.test/api\"\n[delivery.folder.vm]\npath = {share:?}\n"
    ));
    fs::write(&cfg, text).unwrap();
    env.ok(&["new", "fo", "--title", "Fo"]);
    env.ok(&["start", "fo"]);
    for (id, files) in [
        ("fo-v1", &["manual.pdf", "tool.py"][..]),
        ("fo-preview-1", &["preview.pdf"][..]),
    ] {
        let pkg = env.dev().join("fo/delivery").join(id);
        fs::create_dir_all(&pkg).unwrap();
        for f in files {
            fs::write(pkg.join(f), format!("{id}/{f}")).unwrap();
        }
    }
    env.ok(&[
        "package",
        "build",
        "fo-v1",
        "--order",
        "fo",
        "--write-manifest",
    ]);
    env.ok(&[
        "package",
        "build",
        "fo-preview-1",
        "--order",
        "fo",
        "--kind",
        "preview",
        "--write-manifest",
    ]);
    share
}

#[test]
fn folder_copy_uploads_a_package_or_an_artifact_into_the_shared_folder() {
    let env = Env::new();
    let share = order_with_folder(&env);
    let full = ["package", "upload", "fo-v1", "--order", "fo"];
    let preview = ["package", "upload", "fo-preview-1", "--order", "fo"];

    // The default uploader is the folder; a dry run copies nothing.
    let dry = env.ok(&preview);
    assert_eq!(dry["uploader"], "folder:vm");
    assert_eq!(dry["dry_run"], true);
    assert!(fs::read_dir(&share).unwrap().next().is_none());

    // A one-PDF preview copies the PDF, never the zip.
    let sent = env.ok(&[&preview[..], &["--yes"]].concat());
    let pdf = fs::canonicalize(share.join("fo/preview.pdf")).unwrap();
    assert_eq!(
        fs::read_to_string(&pdf).unwrap(),
        "fo-preview-1/preview.pdf"
    );
    assert!(!share.join("fo/fo-preview-1.zip").exists());
    assert_eq!(sent["package"]["channel"], "folder");
    assert_eq!(sent["package"]["uploader"], "folder:vm");
    assert_eq!(sent["url"].as_str().unwrap(), pdf.to_string_lossy());
    assert_eq!(sent["short_url"], Value::Null);
    assert_eq!(sent["expires_at"], Value::Null);
    assert!(sent.get("pwd").is_none());

    // A full package copies the zip, and never overwrites it.
    let sent = env.ok(&[&full[..], &["--yes"]].concat());
    assert_eq!(sent["order_status"], "delivered");
    assert!(share.join("fo/fo-v1.zip").is_file());
    let again = env.err(&[&full[..], &["--yes"]].concat());
    assert_eq!(again, "upload");

    // An artifact is copied the same way.
    let file = env.root.path().join("demo.mp4");
    fs::write(&file, "video").unwrap();
    let file = file.to_string_lossy().into_owned();
    let art = env.ok(&["artifact", "upload", "--order", "fo", &file, "--yes"]);
    assert_eq!(art["artifact"]["uploader"], "folder:vm");
    assert_eq!(
        fs::read_to_string(share.join("fo/demo.mp4")).unwrap(),
        "video"
    );

    // An unmounted share is a config error, also in a dry run.
    fs::remove_dir_all(&share).unwrap();
    assert_eq!(env.err(&preview), "config");
    assert_eq!(env.err(&[&preview[..], &["--yes"]].concat()), "config");
    assert_eq!(
        env.err(&["artifact", "upload", "--order", "fo", &file]),
        "config"
    );
}

// CONTEXT.md: a Delivery Artifact never replaces the package gate. Until
// a full package is sent, the order stays as it is and the envelope's
// warnings name the command that delivers it; the data is unchanged.
#[cfg(unix)]
#[test]
fn an_artifact_upload_says_it_does_not_deliver_the_order() {
    let env = Env::new();
    let share = order_with_folder(&env);
    let file = |name: &str| {
        let f = env.root.path().join(name);
        fs::write(&f, name).unwrap();
        f.to_string_lossy().into_owned()
    };
    let demo = file("demo.mp4");
    let upload = |order: &str, file: &str, yes: bool| -> (Value, Vec<String>) {
        let mut args = vec!["artifact", "upload", "--order", order, file];
        if yes {
            args.push("--yes");
        }
        let (ok, v) = env.run(&args);
        assert!(ok, "{args:?}: {v}");
        assert!(v["data"].get("warnings").is_none(), "{v}");
        let w = v["warnings"].as_array().unwrap();
        let w = w.iter().map(|w| w.as_str().unwrap().to_string()).collect();
        (v["data"].clone(), w)
    };

    // An order in progress with no full package: build one, then send it.
    env.ok(&["new", "bare", "--title", "Bare"]);
    env.ok(&["start", "bare"]);
    let (_, w) = upload("bare", &demo, false);
    assert_eq!(
        w,
        ["order stays in_progress: a delivery artifact does not deliver it; send a full client package (gig package build <package-id> --order bare --kind full --write-manifest, then gig package upload <package-id> --order bare)"]
    );

    // A checked full package is named; the upload itself warns too, and
    // the order stays in progress.
    let checked = "order stays in_progress: a delivery artifact does not deliver it; send a full client package (gig package upload fo-v1 --order fo)";
    assert_eq!(upload("fo", &demo, false).1, [checked]);
    let (data, w) = upload("fo", &demo, true);
    assert_eq!(w, [checked]);
    assert_eq!(data["artifact"]["uploader"], "folder:vm");
    assert!(share.join("fo/demo.mp4").is_file());
    assert_eq!(env.ok(&["show", "fo"])["order"]["status"], "in_progress");
    let shown = strip_sgr(&printed(
        &env,
        &["artifact", "upload", "--order", "fo", &demo],
        120,
        &[("NO_COLOR", "1")],
    ));
    assert!(
        shown.contains("\u{25cf} warning: order stays in_progress: a delivery artifact"),
        "{shown}"
    );

    // A sent preview delivers nothing; a sent full package delivers it.
    env.ok(&[
        "package",
        "upload",
        "fo-preview-1",
        "--order",
        "fo",
        "--yes",
    ]);
    assert_eq!(upload("fo", &demo, false).1, [checked]);
    env.ok(&["package", "upload", "fo-v1", "--order", "fo", "--yes"]);
    let (_, w) = upload("fo", &file("notes.pdf"), true);
    assert!(w.is_empty(), "{w:?}");

    // A revision is in progress again, with its full package already sent.
    assert_eq!(env.ok(&["start", "fo"])["status"], "in_progress");
    assert!(upload("fo", &demo, false).1.is_empty());
    let (_, w) = upload("fo", &file("fix.pdf"), true);
    assert!(w.is_empty(), "{w:?}");
    let shown = strip_sgr(&printed(
        &env,
        &["artifact", "upload", "--order", "fo", &demo],
        120,
        &[("NO_COLOR", "1")],
    ));
    assert!(!shown.contains("warning"), "{shown}");
}

fn json_and_stderr(env: &Env, args: &[&str]) -> (Value, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_gig"))
        .args(args)
        .env("GIG_HOME", env.root.path())
        .current_dir(env.root.path())
        .output()
        .unwrap();
    let stdout = String::from_utf8(out.stdout).unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    // from_str refuses anything after the first document.
    let v: Value = serde_json::from_str(&stdout)
        .unwrap_or_else(|e| panic!("not one JSON document ({e}): {stdout}\nstderr: {stderr}"));
    assert_eq!(v["ok"], true, "{v}\nstderr: {stderr}");
    (v, stderr)
}

// stderr is a pipe here, so progress comes as plain lines. The fake
// baidupcs-go reports 55%, 86% and 100% of 50 MiB, each another 10% done,
// so each gets a line.
#[cfg(unix)]
#[test]
fn uploads_print_progress_on_stderr() {
    let env = Env::new();
    let (_bin_dir, pcs) = order_with_fake_baidupcs(&env);
    let file = env.root.path().join("demo.mp4");
    fs::write(&file, "video").unwrap();
    let file = file.to_string_lossy().into_owned();
    let package = ["package", "upload", "up-v1", "--order", "up"];
    let artifact = ["artifact", "upload", "--order", "up", file.as_str()];
    fn with<'a>(up: &[&'a str], extra: &[&'a str]) -> Vec<&'a str> {
        [up, extra].concat()
    }

    let (dry, stderr) = json_and_stderr(&env, &package);
    assert_eq!(dry["data"]["dry_run"], true);
    assert_eq!(stderr, "");
    let (_, stderr) = json_and_stderr(&env, &with(&artifact, &["--uploader", "baidupcs"]));
    assert_eq!(stderr, "");
    assert!(pcs.calls().is_empty());

    meta_matches(&env, &pcs, &package);
    let (sent, stderr) =
        json_and_stderr(&env, &with(&package, &["--uploader", "baidupcs", "--yes"]));
    assert_eq!(sent["data"]["package"]["status"], "sent");
    let lines: Vec<&str> = stderr.lines().collect();
    assert_eq!(lines.len(), 3, "{stderr}");
    assert!(
        lines[0].starts_with("upload 27.5 MiB / 50.0 MiB (55%) "),
        "{stderr}"
    );
    assert!(
        lines[1].starts_with("upload 43.4 MiB / 50.0 MiB (86%) "),
        "{stderr}"
    );
    assert!(
        lines[2].starts_with("upload 50.0 MiB / 50.0 MiB (100%) "),
        "{stderr}"
    );
    assert!(lines[2].ends_with(" ETA 0s"), "{stderr}");
    assert!(!stderr.contains('\r'), "{stderr:?}");

    meta_matches(&env, &pcs, &artifact);
    let (_, stderr) = json_and_stderr(&env, &with(&artifact, &["--uploader", "baidupcs", "--yes"]));
    assert_eq!(stderr.lines().count(), 3, "{stderr}");
    assert!(stderr.ends_with(" ETA 0s\n"), "{stderr}");
}

// A dry run refuses the uploader name the real run would refuse, so a typo
// in --uploader shows before anything is built or uploaded.
#[cfg(unix)]
#[test]
fn a_dry_run_refuses_an_unknown_uploader() {
    let env = Env::new();
    let (_bin_dir, pcs) = order_with_fake_baidupcs(&env);
    let file = env.root.path().join("demo.mp4");
    fs::write(&file, "video").unwrap();
    let file = file.to_string_lossy().into_owned();
    let package = ["package", "upload", "up-v1", "--order", "up"];
    let artifact = ["artifact", "upload", "--order", "up", file.as_str()];
    for up in [&package[..], &artifact[..]] {
        for bad in ["nope", "s3:missing", "baidupcs:work"] {
            let (ok, v) = env.run(&[up, &["--uploader", bad]].concat());
            assert!(!ok, "{bad}: {v}");
            assert_eq!(v["error"]["code"], "config", "{bad}: {v}");
            assert!(
                v["error"]["message"]
                    .as_str()
                    .unwrap()
                    .contains(bad.trim_start_matches("s3:")),
                "{v}"
            );
        }
    }
    // The configured default is checked the same way.
    let cfg = env.root.path().join("config/config.toml");
    let text = fs::read_to_string(&cfg)
        .unwrap()
        .replace("uploader = \"s3:hk\"", "uploader = \"nope\"");
    fs::write(&cfg, text).unwrap();
    assert_eq!(env.err(&package), "config");
    assert_eq!(env.err(&artifact), "config");
    // With no default, a dry run names no uploader and still succeeds.
    let text = fs::read_to_string(&cfg)
        .unwrap()
        .replace("uploader = \"nope\"", "uploader = \"\"");
    fs::write(&cfg, text).unwrap();
    assert_eq!(env.ok(&package).get("uploader"), None);
    assert_eq!(env.ok(&artifact).get("uploader"), None);
    // A baidupcs-go that does not resolve is the same config error a real
    // run gives, and nothing runs.
    let text = fs::read_to_string(&cfg).unwrap().replace(
        &format!("bin = {:?}", pcs.bin()),
        "bin = \"/nonexistent-gig-dir/baidupcs-go\"",
    );
    fs::write(&cfg, text).unwrap();
    for up in [&package[..], &artifact[..]] {
        let (ok, v) = env.run(&[up, &["--uploader", "baidupcs"]].concat());
        assert!(!ok, "{v}");
        assert_eq!(v["error"]["code"], "config", "{v}");
        let message = v["error"]["message"].as_str().unwrap();
        assert!(message.contains("delivery.baidupcs.bin"), "{v}");
    }
    assert!(pcs.calls().is_empty(), "{:?}", pcs.calls());
}

#[test]
fn config_set_accepts_the_baidupcs_uploader() {
    let env = Env::new();
    let v = env.ok(&["config", "set", "delivery.uploader", "baidupcs"]);
    assert_eq!(v["value"], "baidupcs");
    assert_eq!(
        env.ok(&["config", "get", "delivery.uploader"])["value"],
        "baidupcs"
    );
}

#[cfg(unix)]
mod doctor_baidupcs {
    use super::Env;
    use gig_core::delivery::baidupcs::fake::{FakeBaidupcs, Reply};
    use serde_json::Value;
    use std::fs;
    use std::path::Path;

    fn use_baidupcs(env: &Env, bin: &Path) {
        let cfg = env.root.path().join("config/config.toml");
        let mut text = fs::read_to_string(&cfg).unwrap();
        text.push_str(&format!(
            "[delivery]\nuploader = \"baidupcs\"\n[delivery.baidupcs]\nbin = {bin:?}\n"
        ));
        fs::write(&cfg, text).unwrap();
    }

    fn entries(report: &Value, key: &str) -> Vec<String> {
        report[key]
            .as_array()
            .unwrap_or_else(|| panic!("no {key} in {report}"))
            .iter()
            .map(|p| {
                format!(
                    "{}: {}",
                    p["scope"].as_str().unwrap(),
                    p["message"].as_str().unwrap()
                )
            })
            .collect()
    }

    #[test]
    fn a_logged_in_baidupcs_is_healthy_and_doctor_only_asks_who() {
        let env = Env::new();
        let fake = FakeBaidupcs::install(env.root.path()).unwrap();
        use_baidupcs(&env, &fake.bin());

        let r = env.ok(&["doctor"]);

        assert!(entries(&r, "problems").is_empty(), "{r}");
        assert!(entries(&r, "warnings").is_empty(), "{r}");
        assert_eq!(fake.calls(), vec!["who"]);
    }

    #[test]
    fn a_missing_baidupcs_binary_is_a_problem() {
        let env = Env::new();
        use_baidupcs(&env, &env.root.path().join("no-such-baidupcs-go"));

        let r = env.ok(&["doctor"]);

        let problems = entries(&r, "problems");
        assert_eq!(problems.len(), 1, "{r}");
        assert!(problems[0].starts_with("baidupcs: "), "{r}");
        assert!(problems[0].contains("not found"), "{r}");
        assert!(problems[0].contains("delivery.baidupcs.bin"), "{r}");
    }

    #[test]
    fn a_baidupcs_binary_that_is_not_executable_is_a_problem() {
        use std::os::unix::fs::PermissionsExt;
        let env = Env::new();
        let fake = FakeBaidupcs::install(env.root.path()).unwrap();
        fs::set_permissions(fake.bin(), fs::Permissions::from_mode(0o644)).unwrap();
        use_baidupcs(&env, &fake.bin());

        let r = env.ok(&["doctor"]);

        let problems = entries(&r, "problems");
        assert_eq!(problems.len(), 1, "{r}");
        assert!(problems[0].starts_with("baidupcs: "), "{r}");
        assert!(problems[0].contains("not executable"), "{r}");
        assert!(problems[0].contains("delivery.baidupcs.bin"), "{r}");
    }

    #[test]
    fn a_logged_out_baidupcs_is_a_problem_with_the_login_hint() {
        let env = Env::new();
        let fake = FakeBaidupcs::install(env.root.path()).unwrap();
        fake.reply("who", Reply::who_logged_out()).unwrap();
        use_baidupcs(&env, &fake.bin());

        let r = env.ok(&["doctor"]);

        let problems = entries(&r, "problems");
        assert_eq!(problems.len(), 1, "{r}");
        assert!(problems[0].starts_with("baidupcs: "), "{r}");
        assert!(
            problems[0].contains("! baidupcs-go login -bduss=<BDUSS> -stoken=<STOKEN>"),
            "{r}"
        );
        assert!(!problems[0].contains("upload failed"), "{r}");
    }
}

// The terminal's end and the program's end of a new pty of `cols` x `rows`.
#[cfg(unix)]
fn openpty(cols: u16, rows: u16) -> (fs::File, fs::File) {
    use std::os::fd::FromRawFd;
    let (mut terminal, mut program) = (0, 0);
    let size = libc::winsize {
        ws_row: rows,
        ws_col: cols,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // SAFETY: openpty writes two descriptors through the first two
    // pointers, which point at live locals, and reads the winsize, which
    // lives until the call returns; name and termios may be null.
    let rc = unsafe {
        libc::openpty(
            &mut terminal,
            &mut program,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &size as *const libc::winsize as *mut libc::winsize,
        )
    };
    assert_eq!(rc, 0, "openpty: {}", std::io::Error::last_os_error());
    // SAFETY: both descriptors are open and owned by nothing else.
    unsafe {
        (
            fs::File::from_raw_fd(terminal),
            fs::File::from_raw_fd(program),
        )
    }
}

// `gig` with the pty's program end as stdin, stdout, stderr and
// controlling terminal, so it can open /dev/tty as a program in a
// terminal does.
#[cfg(unix)]
fn gig_on(program: &fs::File, home: &Path, args: &[&str]) -> Command {
    use std::os::unix::process::CommandExt;
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_gig"));
    cmd.args(args)
        .env("GIG_HOME", home)
        .env("COLORTERM", "truecolor")
        .env("TERM", "xterm-256color")
        .stdin(program.try_clone().unwrap())
        .stdout(program.try_clone().unwrap())
        .stderr(program.try_clone().unwrap());
    // SAFETY: setsid and ioctl are async-signal-safe; the child gets its
    // own session with the pty as controlling terminal.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    cmd
}

#[cfg(unix)]
#[derive(Clone, Copy)]
enum End {
    Quit,
    Signal(libc::c_int),
}

// The test plays the terminal on a pty: it answers OSC 11 with
// `background` (`None`: DA1 only, as a terminal without OSC 11 does), then
// sends `q` once a frame is drawn.
#[cfg(unix)]
fn dashboard_on_a_terminal(args: &[&str], background: Option<&str>) -> (String, bool) {
    let (out, asked, status) = dashboard_until(args, background, End::Quit);
    assert!(status.success(), "{status}");
    (out, asked)
}

#[cfg(unix)]
fn dashboard_until(
    args: &[&str],
    background: Option<&str>,
    end: End,
) -> (String, bool, std::process::ExitStatus) {
    use std::io::{Read, Write};
    use std::os::fd::AsRawFd;
    use std::time::{Duration, Instant};

    let root = tempfile::tempdir().unwrap();
    let (mut terminal, program) = openpty(80, 24);
    let mut child = gig_on(&program, root.path(), args).spawn().unwrap();
    drop(program);

    let mut out = Vec::new();
    let mut asked = false;
    let mut quit_at = None;
    let started = Instant::now();
    let mut buf = [0u8; 65536];
    while started.elapsed() < Duration::from_secs(10) {
        let mut fd = libc::pollfd {
            fd: terminal.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one pollfd, pointing at a live local.
        let ready = unsafe { libc::poll(&mut fd, 1, 50) };
        if ready > 0 {
            match terminal.read(&mut buf) {
                Ok(n) if n > 0 => out.extend_from_slice(&buf[..n]),
                _ => break,
            }
        }
        let seen = |needle: &[u8]| out.windows(needle.len()).any(|w| w == needle);
        if !asked && seen(b"\x1b]11;?\x1b\\") {
            asked = true;
            if let Some(rgb) = background {
                write!(terminal, "\x1b]11;rgb:{rgb}\x1b\\").unwrap();
            }
            terminal.write_all(b"\x1b[?62;22c").unwrap();
        }
        if quit_at.is_none() && seen(b"48;2;") {
            quit_at = Some(Instant::now() + Duration::from_millis(500));
        }
        if quit_at.is_some_and(|t| Instant::now() >= t) {
            match end {
                End::Quit => terminal.write_all(b"q").unwrap(),
                // SAFETY: kill only reads its two integer arguments.
                End::Signal(sig) => unsafe {
                    libc::kill(child.id() as libc::pid_t, sig);
                },
            }
            quit_at = Some(Instant::now() + Duration::from_secs(60));
        }
        if child.try_wait().unwrap().is_some() {
            break;
        }
    }
    // What the dashboard wrote on its way out.
    let mut fd = libc::pollfd {
        fd: terminal.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: one pollfd, pointing at a live local.
    while unsafe { libc::poll(&mut fd, 1, 100) } > 0 {
        match terminal.read(&mut buf) {
            Ok(n) if n > 0 => out.extend_from_slice(&buf[..n]),
            _ => break,
        }
    }
    let status = child.wait().unwrap();
    (String::from_utf8_lossy(&out).into_owned(), asked, status)
}

// A kill (shutdown, pkill) must not leave the shell on the alternate
// screen with mouse reporting on.
#[cfg(unix)]
#[test]
fn a_terminating_signal_gives_the_terminal_back() {
    for sig in [libc::SIGTERM, libc::SIGHUP] {
        let (out, _, status) = dashboard_until(&["--theme", "auto"], None, End::Signal(sig));
        assert_eq!(status.code(), Some(128 + sig), "{status}");
        let drawn = out.rfind("48;2;").expect("a frame was drawn");
        let tail = &out[drawn..];
        assert!(
            tail.contains("\x1b[?1049l"),
            "left the alternate screen: {tail:?}"
        );
        assert!(tail.contains("\x1b[?1000l"), "mouse off: {tail:?}");
    }
}

// README, Dashboard: the dashboard asks the terminal for its background at
// start; `--theme auto` takes the dark or the light theme, a name pins one
// (asked all the same, so choosing auto later takes the right slot).
#[cfg(unix)]
#[test]
fn theme_auto_follows_the_terminal_background() {
    // Page backgrounds of gig-light, gig-dark and nord.
    let light = "48;2;247;246;242";
    let dark = "48;2;20;22;26";
    for (args, background, page, asks) in [
        (
            &["--theme", "auto"][..],
            Some("ffff/ffff/ffff"),
            light,
            true,
        ),
        (&["--theme", "auto"][..], Some("1e1e/1e1e/2e2e"), dark, true),
        (&["tui"][..], Some("f7f7/f6f6/f2f2"), light, true),
        (&["--theme", "auto"][..], None, dark, true),
        (
            &["--theme", "nord"][..],
            Some("ffff/ffff/ffff"),
            "48;2;46;52;64",
            true,
        ),
    ] {
        let (screen, asked) = dashboard_on_a_terminal(args, background);
        assert_eq!(asked, asks, "{args:?}");
        assert!(screen.contains(page), "{args:?} {background:?}: no {page}");
    }
}

// Printed views (README, top: on a terminal the same result prints as a
// readable view). The fixture has an order in every state, a long CJK
// title, a Pan Share, a Short Link, a Folder Copy, an artifact, notes, a
// scorecard and quote drafts, written through gig-core into the real
// database; dates count back from today, so days in status stay put.
#[cfg(unix)]
fn printed_fixture(env: &Env) {
    use gig_core::clock;
    use gig_core::config::{Config, Paths};
    use gig_core::models::{Channel, OrderStatus as S, PackageKind, PackageStatus, ProjectType};
    use gig_core::repo::{artifacts, events, orders as repo_orders, packages};
    use gig_core::services::{drafts, orders, Ctx};

    let paths = Paths::under_root(env.root.path());
    let config = Config::load(&paths.config_file).unwrap();
    let conn = gig_core::db::open(&paths.db_file).unwrap();
    let ctx = Ctx {
        paths,
        config,
        conn,
    };
    let today = clock::today();
    let ago = |days: i64| clock::date_plus_days(&today, -days).unwrap();
    let at = |days: i64| format!("{}T09:00:00Z", ago(days));
    type Spec<'a> = (
        &'a str,
        &'a str,
        ProjectType,
        i64,
        S,
        Vec<(&'static str, String)>,
    );
    let specs: Vec<Spec> = vec![
        (
            "lake-sediment-paper-opt",
            "南方水库底泥重金属预测模型优化与《环境科学学报》矢量图修订",
            ProjectType::ResearchWriting,
            160_000,
            S::Delivered,
            vec![
                ("created_at", at(40)),
                ("started_at", at(39)),
                ("delivered_at", at(26)),
            ],
        ),
        (
            "volleyball-spike-gui",
            "3D CNN 排球扣杀动作识别图形程序",
            ProjectType::CvMl,
            100_000,
            S::Delivered,
            vec![
                ("created_at", at(20)),
                ("started_at", at(19)),
                ("delivered_at", at(3)),
            ],
        ),
        (
            "ftir-polymer-analysis",
            "高分子薄膜 FTIR 光谱分析与图表改版",
            ProjectType::DataProcessing,
            120_000,
            S::Paid,
            vec![
                ("created_at", at(30)),
                ("delivered_at", at(12)),
                ("paid_at", ago(10)),
                ("received_at", ago(8)),
                ("warranty_until", clock::date_plus_days(&today, 15).unwrap()),
            ],
        ),
        (
            "lidar-ground-filter",
            "LiDAR point cloud ground filtering script",
            ProjectType::Tool,
            310_000,
            S::Paid,
            vec![
                ("created_at", at(60)),
                ("delivered_at", at(45)),
                ("paid_at", ago(40)),
                ("received_at", ago(40)),
                ("warranty_until", ago(10)),
            ],
        ),
        (
            "music-education-review-paper",
            "音乐教育方向核心期刊综述论文",
            ProjectType::ResearchWriting,
            1_300_000,
            S::InProgress,
            vec![("created_at", at(76)), ("started_at", at(74))],
        ),
        (
            "pump-full-hydraulics",
            "PUMP 后续单：完整版分段水力与模型整合",
            ProjectType::Tool,
            600_000,
            S::InProgress,
            vec![("created_at", at(9)), ("started_at", at(8))],
        ),
        (
            "kb-png-compress",
            "KB PNG 素材图纵向压缩工具",
            ProjectType::Custom,
            80_000,
            S::Queued,
            vec![("created_at", at(2))],
        ),
        (
            "invoice-ocr-batch",
            "发票识别与报销单批量整理",
            ProjectType::CvMl,
            450_000,
            S::Archived,
            vec![
                ("created_at", at(200)),
                ("delivered_at", at(180)),
                ("paid_at", ago(176)),
                ("warranty_until", ago(146)),
                ("archived_at", at(140)),
            ],
        ),
        (
            "stock-crawler",
            "股票数据爬虫",
            ProjectType::DataProcessing,
            50_000,
            S::Cancelled,
            vec![("created_at", at(100)), ("cancelled_at", at(98))],
        ),
    ];
    for (slug, title, kind, price, status, dates) in &specs {
        let created = orders::new(
            &ctx,
            &orders::NewOrderInput {
                slug,
                title,
                price_minor: Some(*price),
                currency: None,
                cut_ratio: None,
                project_types: std::slice::from_ref(kind),
                material_path: None,
                platform: Some("xianyu"),
                external_id: None,
                client_words: (*slug == "lake-sediment-paper-opt").then_some(
                    "图要矢量格式, 《环境科学学报》的模板; 两周内交初稿, 之后按审稿意见改",
                ),
                from_draft: false,
                adopt: false,
                adopt_status: None,
                no_scaffold: true,
            },
        )
        .unwrap();
        let id = created.order.id;
        repo_orders::set_status(&ctx.conn, id, *status).unwrap();
        if *status == S::Cancelled {
            repo_orders::set_text(&ctx.conn, id, "cancel_reason", Some("客户另找他人")).unwrap();
        }
        for (col, value) in dates {
            repo_orders::set_text(&ctx.conn, id, col, Some(value)).unwrap();
        }
    }
    let id = |slug: &str| repo_orders::resolve(&ctx.conn, slug).unwrap().id;
    let package = |order: &str,
                   package_id: &str,
                   kind: PackageKind,
                   status: PackageStatus,
                   channel: Option<Channel>,
                   uploader: Option<&str>,
                   remote_url: Option<&str>,
                   short_url: Option<&str>,
                   days: i64| {
        let stamp = at(days);
        let sent = (status == PackageStatus::Sent).then_some(stamp.as_str());
        packages::upsert(
            &ctx.conn,
            &packages::NewPackage {
                order_id: id(order),
                package_id,
                kind,
                dir: "",
                manifest_path: "",
                zip_path: "",
                zip_sha256: None,
                file_count: Some(if kind == PackageKind::Full { 86 } else { 1 }),
                status,
                checked_at: Some(&stamp),
                sent_at: sent,
                channel,
                uploader,
                remote_url,
                short_url,
                expires_at: None,
                created_at: &stamp,
            },
        )
        .unwrap();
    };
    package(
        "lake-sediment-paper-opt",
        "lake-sediment-paper-opt-preview-2026-12-14",
        PackageKind::Preview,
        PackageStatus::Sent,
        Some(Channel::Oss),
        Some("s3:r2"),
        Some("https://r2.example.com/soil-preview.pdf"),
        Some("https://go.jczhang.cc/4d5e6f70"),
        28,
    );
    package(
        "lake-sediment-paper-opt",
        "lake-sediment-paper-opt-v1.0.0",
        PackageKind::Full,
        PackageStatus::Sent,
        Some(Channel::Pan),
        Some("baidupcs"),
        Some("https://pan.baidu.com/s/1AbCdEfGhIjKlMnOpQr_xYQ?pwd=x7k2"),
        None,
        26,
    );
    package(
        "pump-full-hydraulics",
        "pump-full-hydraulics-preview",
        PackageKind::Preview,
        PackageStatus::Sent,
        Some(Channel::Folder),
        Some("folder:vm"),
        Some("/mnt/virtiofs/pump-full-hydraulics/pump-full-hydraulics-preview.pdf"),
        None,
        2,
    );
    package(
        "pump-full-hydraulics",
        "pump-full-hydraulics-v2.1.0",
        PackageKind::Full,
        PackageStatus::Checked,
        None,
        None,
        None,
        None,
        1,
    );
    artifacts::insert(
        &ctx.conn,
        &artifacts::NewArtifact {
            order_id: id("lake-sediment-paper-opt"),
            local_path: Some("/home/jc/dev/lake-sediment-paper-opt/reviewer-response.pdf"),
            uploader: Some("s3:r2"),
            remote_url: Some("https://r2.example.com/reviewer-response.pdf"),
            short_url: Some("https://go.jczhang.cc/8f9e0d1c"),
            expires_at: None,
            uploaded_at: &at(25),
        },
    )
    .unwrap();
    orders::change(
        &ctx,
        Some("lake-sediment-paper-opt"),
        "加一张矢量版流程图, 并按审稿意见重排图 3 的色标",
        20_000,
    )
    .unwrap();
    events::insert(
        &ctx.conn,
        id("pump-full-hydraulics"),
        "check_rejected",
        Some("pump-full-hydraulics-preview: secrets in config/.env"),
        &at(1),
    )
    .unwrap();
    for (slug, days, text) in [
        ("lake-sediment-paper-opt", 27, "客户确认收到预览, 等待最终确认"),
        (
            "lake-sediment-paper-opt",
            25,
            "sent the reviewer response with the vector figures; the client will forward it to the journal",
        ),
    ] {
        repo_orders::append_note(&ctx.conn, id(slug), &at(days), text).unwrap();
    }
    orders::scorecard(
        &ctx,
        Some("ftir-polymer-analysis"),
        &orders::ScorecardInput {
            decisions: 3,
            repeat_questions: 1,
            cleanups: 0,
            report_reworks: 0,
            score: 4,
            note: Some("清楚的需求, 一次改版".into()),
        },
    )
    .unwrap();
    drafts::new(
        &ctx,
        "pcb-defect-yolo",
        Some("PCB 缺陷检测 YOLO 模型训练与部署"),
        Some("/mnt/materials/pcb"),
        Some(ProjectType::CvMl),
    )
    .unwrap();
    drafts::new(&ctx, "mono-ocr", Some("Mono OCR"), None, None).unwrap();
    drafts::drop(&ctx, "mono-ocr", "预算太低, 不做了", true).unwrap();
}

// What `gig <args>` prints on a pty `cols` wide, the terminal's own `\r\n`
// back to `\n`.
#[cfg(unix)]
fn printed(env: &Env, args: &[&str], cols: u16, vars: &[(&str, &str)]) -> String {
    use std::io::Read;
    let (mut terminal, program) = openpty(cols, 40);
    let mut cmd = gig_on(&program, env.root.path(), args);
    // The looks come from the test, not from the shell that runs it.
    for var in [
        "NO_COLOR",
        "GIG_TUI_THEME",
        "GIG_TUI_THEME_DARK",
        "GIG_TUI_THEME_LIGHT",
        "GIG_TUI_ICONS",
    ] {
        cmd.env_remove(var);
    }
    cmd.envs(vars.iter().copied());
    let mut child = cmd.spawn().unwrap();
    // The read below ends only once no copy of the program's end is open.
    drop(cmd);
    drop(program);
    let mut out = Vec::new();
    let mut buf = [0u8; 65536];
    // Linux reports EIO once the program's end is closed.
    while let Ok(n) = terminal.read(&mut buf) {
        if n == 0 {
            break;
        }
        out.extend_from_slice(&buf[..n]);
    }
    child.wait().unwrap();
    String::from_utf8(out).unwrap().replace("\r\n", "\n")
}

#[cfg(unix)]
#[test]
fn a_terminal_of_no_width_prints_at_a_default_width() {
    let env = Env::new();
    env.ok(&[
        "new",
        "zero",
        "--title",
        "Zero",
        "--price",
        "800",
        "--no-scaffold",
    ]);
    let out = strip_sgr(&printed(&env, &["show", "zero"], 0, &[("NO_COLOR", "1")]));
    assert!(out.contains("no packages"), "{out}");
    assert!(
        !out.lines().any(|l| l.trim().is_empty() && !l.is_empty()),
        "{out:?}"
    );
}

// Result lines wrap at spaces to the terminal and hang under their text.
#[cfg(unix)]
#[test]
fn long_warnings_wrap_to_the_terminal() {
    let env = Env::new();
    let new = [
        "new",
        "wrap",
        "--title",
        "Wrap",
        "--price",
        "800",
        "--no-scaffold",
    ];
    let out = strip_sgr(&printed(&env, &new, 80, &[("NO_COLOR", "1")]));
    assert!(out.contains("cut ratio not given"), "{out}");
    {
        use gig_core::config::Paths;
        use gig_core::models::OrderStatus;
        use gig_core::repo::orders as repo_orders;
        let paths = Paths::under_root(env.root.path());
        let conn = gig_core::db::open(&paths.db_file).unwrap();
        let id = repo_orders::resolve(&conn, "wrap").unwrap().id;
        repo_orders::set_status(&conn, id, OrderStatus::Paid).unwrap();
        repo_orders::set_text(&conn, id, "paid_at", Some("2026-12-01")).unwrap();
        repo_orders::set_text(&conn, id, "platform", Some("xianyu")).unwrap();
    }
    let out = strip_sgr(&printed(
        &env,
        &["archive", "--order", "wrap"],
        80,
        &[("NO_COLOR", "1")],
    ));
    assert!(out.contains("payout not recorded"), "{out}");
    for row in out
        .lines()
        .filter(|r| r.contains("warning:") || r.starts_with("  "))
    {
        assert!(gig_tui::text::width(row) <= 80, "{row:?}\n{out}");
    }
    let rows: Vec<&str> = out
        .lines()
        .skip_while(|r| !r.starts_with("● warning"))
        .collect();
    assert!(
        rows.len() >= 2 && rows[1].starts_with("  paid --received"),
        "{out}"
    );
}

#[cfg(unix)]
fn strip_sgr(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        for c in chars.by_ref() {
            if c == 'm' {
                break;
            }
        }
    }
    out
}

#[cfg(unix)]
const PRINTED: [(&str, &[&str]); 8] = [
    ("ls", &["ls"]),
    ("ls-all", &["ls", "--all"]),
    ("show", &["show", "lake-sediment-paper-opt"]),
    ("show-paid", &["show", "ftir-polymer-analysis"]),
    ("package-ls", &["package", "ls", "pump-full-hydraulics"]),
    ("draft-ls", &["draft", "ls", "--all"]),
    ("doctor", &["doctor"]),
    (
        "dry-run",
        &["cancel", "kb-png-compress", "--reason", "客户改主意"],
    ),
];

// README, top: on a terminal the views fit the terminal and wear the
// dashboard's look; `--no-icons`, NO_COLOR and `--json` work there too.
// Each view is also written as SVG to target/cli-shots/ (TUI-DESIGN
// section 16), the repeatable artifact `rsvg-convert` turns into PNG.
#[cfg(unix)]
#[test]
fn printed_views_fit_the_terminal_in_the_dashboard_look() {
    let env = Env::fixed("gig-cli-shots");
    printed_fixture(&env);
    let width = gig_tui::text::width;
    for (name, args) in PRINTED {
        for cols in [80u16, 120] {
            let out = printed(&env, args, cols, &[]);
            let plain = strip_sgr(&out);
            // Paths and links are printed whole, so they can be copied: a
            // row may pass the width only by one of them.
            let whole = |row: &str| {
                row.split(' ').any(|word| {
                    (word.starts_with('/') || word.starts_with("http"))
                        && width(row) - width(word) < usize::from(cols)
                })
            };
            for row in plain.lines() {
                assert!(
                    width(row) <= usize::from(cols) || whole(row),
                    "{name} at {cols}: {} cells: {row:?}\n{plain}",
                    width(row)
                );
            }
            // `auto` prints in the dark theme on any terminal; a light one
            // is pinned by name.
            for (theme, terms) in [
                ("gig-dark", &shots::TERMINALS[..]),
                ("gig-light", &shots::TERMINALS[1..]),
            ] {
                let out = printed(&env, args, cols, &[("GIG_TUI_THEME", theme)]);
                for term in terms {
                    shots::write(
                        &format!("{name}-{theme}-on-{}-{cols}", term.name),
                        &out,
                        cols,
                        term,
                    );
                }
            }
        }
    }

    let ls = printed(&env, &["ls"], 80, &[]);
    let plain = strip_sgr(&ls);
    // The requirement change put 200 on top of soil's 1,600.
    assert!(plain.starts_with("● Owed  2 · 2,800 CNY\n"), "{plain}");
    assert!(
        !plain.contains(" paid             ·"),
        "paid orders count days: {plain}"
    );
    assert!(
        plain.contains("\n● In warranty  2 · 4,300 CNY\n"),
        "{plain}"
    );
    // An archived order still waiting for its payout closes the list.
    assert!(plain.contains("\n● Closed  1\n"), "{plain}");
    assert!(
        plain.contains("\u{f0ad} pump-full-hydraulics"),
        "type icon: {plain}"
    );
    // Chips are filled; overdue days are bold.
    assert!(ls.contains(" \u{f06a} delivered \x1b[0m"), "{ls:?}");
    assert!(ls.contains("48;2;"), "{ls:?}");
    assert!(ls.contains("\x1b[1;38;2;"), "{ls:?}");

    let bare = strip_sgr(&printed(&env, &["ls", "--no-icons"], 80, &[]));
    assert!(
        !bare.chars().any(|c| ('\u{f000}'..='\u{f2e0}').contains(&c)),
        "{bare}"
    );
    assert!(bare.contains("  pump-full-hydraulics   "), "{bare}");

    let no_color = printed(
        &env,
        &["show", "lake-sediment-paper-opt"],
        80,
        &[("NO_COLOR", "1")],
    );
    assert!(!no_color.contains('\x1b'), "{no_color:?}");
    assert!(
        no_color.contains("[\u{f06a} delivered]  #1 lake-sediment-paper-opt"),
        "{no_color}"
    );

    // The JSON document does not change by a byte on a terminal.
    let piped = Command::new(env!("CARGO_BIN_EXE_gig"))
        .args(["show", "ftir-polymer-analysis"])
        .env("GIG_HOME", env.root.path())
        .output()
        .unwrap();
    let forced = printed(&env, &["show", "ftir-polymer-analysis", "--json"], 80, &[]);
    assert_eq!(forced, String::from_utf8(piped.stdout).unwrap());

    let failed = strip_sgr(&printed(&env, &["show", "nope"], 80, &[]));
    assert_eq!(
        failed,
        "● gig show: not found: order \"nope\"  (not_found)\n"
    );
}

fn skill_templates() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../skill/partjob/templates")
}

// A mixed order (thermal-video-curve: a tool whose core is image
// recognition) used to get the second type's rules copied by hand.
#[test]
fn new_with_several_types_renders_each_agents_section_in_order() {
    let env = Env::new();
    let tpl = skill_templates();
    let vars = [("GIG_GENERAL_TEMPLATES_DIR", tpl.to_str().unwrap())];
    let new = |slug: &str, types: &[&str]| {
        let mut args = vec![
            "new",
            slug,
            "--title",
            "Thermal video curve",
            "--price",
            "800",
            "--material",
            "/mnt/virtiofs/000001",
        ];
        args.extend(types);
        let (ok, v) = env.run_with(env.root.path(), &vars, &args);
        assert!(ok, "{args:?}: {v}");
        v["data"].clone()
    };
    let agents = |slug: &str| fs::read_to_string(env.dev().join(slug).join("AGENTS.md")).unwrap();

    let mixed = new("mixed", &["--type", "tool,cv_ml"]);
    assert_eq!(mixed["order"]["project_type"], "tool", "{mixed}");
    let mut keys: Vec<&str> = mixed
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "created_files",
            "moved_files",
            "next_action",
            "order",
            "warnings"
        ]
    );
    let text = agents("mixed");
    let at = |h: &str| {
        let found: Vec<_> = text.match_indices(h).collect();
        assert_eq!(found.len(), 1, "{h} in\n{text}");
        found[0].0
    };
    assert!(at("\n## Tool projects\n") < at("\n## CV / ML projects\n"));
    assert!(at("\n## CV / ML projects\n") < at("\n## Project-specific\n"));
    assert!(text.contains("PyInstaller onefile"), "{text}");
    assert!(text.contains("remote GPU server"), "{text}");
    assert!(text.contains("`/mnt/virtiofs/000001`"), "{text}");

    // The flag repeated means the same list.
    new("repeated", &["--type", "tool", "--type", "cv_ml"]);
    assert_eq!(agents("repeated"), text);

    // One type: the typed template rendered whole, as before.
    let solo = new("solo", &["--type", "tool"]);
    let before = gig_core::templates::render(&tpl, "AGENTS.tool.md.j2", &solo["order"]).unwrap();
    assert_eq!(agents("solo"), before);
}

#[test]
fn new_refuses_a_repeated_or_unknown_type() {
    let env = Env::new();
    for types in [
        &["--type", "tool,cv_ml,tool"][..],
        &["--type", "tool", "--type", "tool"][..],
    ] {
        let mut args = vec!["new", "twice", "--title", "Twice"];
        args.extend(types);
        let (ok, v) = env.run(&args);
        assert!(!ok);
        assert_eq!(v["error"]["code"], "invalid_input", "{v}");
        assert_eq!(
            v["error"]["message"],
            "invalid input: project type tool is given twice"
        );
    }
    assert!(!env.dev().join("twice").exists());

    // Unknown types stay clap's usage error, the list's as one type's.
    let usage = |types: &str| {
        let out = Command::new(env!("CARGO_BIN_EXE_gig"))
            .args(["new", "odd", "--title", "Odd", "--type", types])
            .env("GIG_HOME", env.root.path())
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{types}");
        assert!(out.stdout.is_empty());
        String::from_utf8(out.stderr).unwrap()
    };
    let one = usage("robotics");
    assert!(
        one.starts_with("error: invalid value 'robotics' for '--type <PROJECT_TYPE>'"),
        "{one}"
    );
    assert_eq!(usage("tool,robotics"), one);
    assert_eq!(env.ok(&["ls", "--all"])["orders"], serde_json::json!([]));
}

#[cfg(unix)]
mod shots;
