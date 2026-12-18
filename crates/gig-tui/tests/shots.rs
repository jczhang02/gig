// Snapshot artifact (TUI-SPEC section 10, TUI-DESIGN section 15): a fixture
// database built through gig-core in a temporary gig home, drawn at 80x24
// and 120x36 in gig-dark and gig-light for every view and dock state
// (dialogs, docked forms and the theme picker included), and written as
// SVG to target/tui-shots/<view>-<state>-<theme>-<W>x<H>.svg.
// `rsvg-convert -z 1.5 in.svg -o out.png` turns them into the PNGs that go
// into pull requests.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use gig_core::clock::Zone;
use gig_core::config::{Config, Paths, Tui};
use gig_core::db;
use gig_core::models::{Channel, OrderStatus, PackageKind, PackageStatus, ProjectType};
use gig_core::repo::{artifacts, events, orders as repo_orders, packages};
use gig_core::services::{drafts, orders, packages as package_service, Ctx};
use gig_tui::actions;
use gig_tui::app::{App, Clip, UiState, View};
use gig_tui::clipboard::Copied;
use gig_tui::data::{Calendar, Snapshot};
use gig_tui::dock::{Busy, Focus, InputMode, Panel, ResultLine};
use gig_tui::icons::Icons;
use gig_tui::text::width;
use gig_tui::theme::{Appearance, ColorMode, Theme};
use gig_tui::themes::Catalog;
use gig_tui::ui::{self, RenderCx};
use gig_tui::upload::{Running, UploadJob, UploadKind, Uploaded};
use gig_tui::views::detail::Item;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::style::{Color, Modifier};
use ratatui::Terminal;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const TODAY: &str = "2026-12-16";

const SIZES: [(u16, u16); 2] = [(80, 24), (120, 36)];

const FOLDED: [(u16, u16); 2] = [(79, 24), (120, 23)];

fn test_ctx(root: &Path) -> Ctx {
    let paths = Paths::under_root(root);
    paths.ensure_dirs().unwrap();
    let mut config = Config::default();
    config.general.dev_root = root.join("dev");
    config.general.archive_root = root.join("archive");
    config.general.templates_dir = root.join("templates");
    std::fs::create_dir_all(&config.general.dev_root).unwrap();
    std::fs::create_dir_all(&config.general.templates_dir).unwrap();
    std::fs::write(
        config.general.templates_dir.join("NOTES.md.j2"),
        "# {{ slug }}\n\nmaterial: {{ material_path }}\n",
    )
    .unwrap();
    // The uploader dialogs offer these; baidupcs is configured, so it is
    // offered whatever this machine's PATH holds.
    let d = &mut config.delivery;
    d.uploader = "s3:r2".into();
    d.s3.insert("r2".into(), gig_core::config::S3::default());
    d.folder.insert(
        "vm".into(),
        gig_core::config::Folder {
            path: root.join("vm"),
        },
    );
    d.baidupcs.bin = "/usr/bin/baidupcs-go".into();
    let conn = db::open(&paths.db_file).unwrap();
    Ctx {
        paths,
        config,
        conn,
    }
}

struct Spec {
    slug: &'static str,
    title: &'static str,
    kind: ProjectType,
    price: i64,
    platform: &'static str,
    status: OrderStatus,
    // (column, value) pairs that date the order's lifecycle.
    dates: &'static [(&'static str, &'static str)],
}

const ORDERS: &[Spec] = &[
    Spec {
        slug: "lake-sediment-paper-opt",
        title: "南方水库底泥重金属预测模型优化与《环境科学学报》矢量图修订",
        kind: ProjectType::ResearchWriting,
        price: 160_000,
        platform: "xianyu",
        status: OrderStatus::Delivered,
        dates: &[
            ("created_at", "2026-11-28T09:00:00Z"),
            ("started_at", "2026-11-29T09:00:00Z"),
            ("delivered_at", "2026-12-16T05:38:00Z"),
        ],
    },
    Spec {
        slug: "volleyball-spike-gui",
        title: "3D CNN 排球扣杀动作识别图形程序",
        kind: ProjectType::CvMl,
        price: 100_000,
        platform: "xianyu",
        status: OrderStatus::Delivered,
        dates: &[
            ("created_at", "2026-11-02T09:00:00Z"),
            ("started_at", "2026-11-03T09:00:00Z"),
            ("delivered_at", "2026-11-20T09:00:00Z"),
        ],
    },
    Spec {
        slug: "ftir-polymer-analysis",
        title: "高分子薄膜 FTIR 光谱分析与图表改版",
        kind: ProjectType::DataProcessing,
        price: 120_000,
        platform: "xianyu",
        status: OrderStatus::Paid,
        dates: &[
            ("created_at", "2026-11-10T09:00:00Z"),
            ("started_at", "2026-11-11T09:00:00Z"),
            ("delivered_at", "2026-11-26T09:00:00Z"),
            ("paid_at", "2026-12-01"),
            ("received_at", "2026-12-03"),
            ("warranty_until", "2026-12-31"),
        ],
    },
    Spec {
        slug: "music-education-review-paper",
        title: "音乐教育方向核心期刊综述论文",
        kind: ProjectType::ResearchWriting,
        price: 1_300_000,
        platform: "xianyu",
        status: OrderStatus::InProgress,
        dates: &[
            ("created_at", "2026-10-01T09:00:00Z"),
            ("started_at", "2026-10-03T09:00:00Z"),
        ],
    },
    Spec {
        slug: "pump-full-hydraulics",
        title: "PUMP 后续单：完整版分段水力与模型整合",
        kind: ProjectType::Tool,
        price: 600_000,
        platform: "xianyu",
        status: OrderStatus::InProgress,
        dates: &[
            ("created_at", "2026-12-07T09:00:00Z"),
            ("started_at", "2026-12-08T09:00:00Z"),
        ],
    },
    Spec {
        slug: "kb-png-compress",
        title: "KB PNG 素材图纵向压缩工具",
        kind: ProjectType::Tool,
        price: 80_000,
        platform: "xianyu",
        status: OrderStatus::Queued,
        dates: &[("created_at", "2026-12-14T09:00:00Z")],
    },
    Spec {
        slug: "invoice-ocr-batch",
        title: "发票识别与报销单批量整理",
        kind: ProjectType::CvMl,
        price: 450_000,
        platform: "xianyu",
        status: OrderStatus::Archived,
        dates: &[
            ("created_at", "2026-06-01T09:00:00Z"),
            ("started_at", "2026-06-02T09:00:00Z"),
            ("delivered_at", "2026-06-20T09:00:00Z"),
            ("paid_at", "2026-06-24"),
            ("received_at", "2026-06-24"),
            ("warranty_until", "2026-07-24"),
            ("archived_at", "2026-08-01T09:00:00Z"),
        ],
    },
    Spec {
        slug: "thesis-figures-redraw",
        title: "硕士论文插图重绘 (32 幅)",
        kind: ProjectType::Custom,
        price: 1_000_000,
        platform: "taobao",
        status: OrderStatus::Archived,
        dates: &[
            ("created_at", "2026-03-20T09:00:00Z"),
            ("started_at", "2026-03-21T09:00:00Z"),
            ("delivered_at", "2026-04-10T09:00:00Z"),
            ("paid_at", "2026-04-12"),
            ("received_at", "2026-04-12"),
            ("warranty_until", "2026-05-12"),
            ("archived_at", "2026-05-20T09:00:00Z"),
        ],
    },
    Spec {
        slug: "lidar-ground-filter",
        title: "LiDAR point cloud ground filtering script",
        kind: ProjectType::Tool,
        price: 310_000,
        platform: "xianyu",
        status: OrderStatus::Archived,
        dates: &[
            ("created_at", "2026-04-28T09:00:00Z"),
            ("started_at", "2026-04-29T09:00:00Z"),
            ("delivered_at", "2026-05-15T09:00:00Z"),
            ("paid_at", "2026-05-18"),
            ("received_at", "2026-05-18"),
            ("warranty_until", "2026-06-18"),
            ("archived_at", "2026-06-25T09:00:00Z"),
        ],
    },
    // Confirmed and archived, the platform payout not in yet: Money's
    // awaiting-payout line.
    Spec {
        slug: "survey-chart-batch",
        title: "Survey results chart batch",
        kind: ProjectType::DataProcessing,
        price: 250_000,
        platform: "xianyu",
        status: OrderStatus::Archived,
        dates: &[
            ("created_at", "2026-10-20T09:00:00Z"),
            ("started_at", "2026-10-21T09:00:00Z"),
            ("delivered_at", "2026-11-05T09:00:00Z"),
            ("paid_at", "2026-11-08"),
            ("warranty_until", "2026-11-23"),
            ("archived_at", "2026-12-10T09:00:00Z"),
        ],
    },
    Spec {
        slug: "stock-crawler",
        title: "股票数据爬虫",
        kind: ProjectType::DataProcessing,
        price: 50_000,
        platform: "xianyu",
        status: OrderStatus::Cancelled,
        dates: &[
            ("created_at", "2026-09-01T09:00:00Z"),
            ("cancelled_at", "2026-09-03T09:00:00Z"),
        ],
    },
];

fn fixture(root: &Path) -> Ctx {
    let ctx = test_ctx(root);
    for o in ORDERS {
        let created = orders::new(
            &ctx,
            &orders::NewOrderInput {
                slug: o.slug,
                title: o.title,
                price_minor: Some(o.price),
                currency: None,
                cut_ratio: None,
                project_types: std::slice::from_ref(&o.kind),
                material_path: None,
                platform: Some(o.platform),
                external_id: None,
                client_words: None,
                from_draft: false,
                adopt: false,
                adopt_status: None,
                no_scaffold: true,
            },
        )
        .unwrap();
        let id = created.order.id;
        repo_orders::set_status(&ctx.conn, id, o.status).unwrap();
        for (col, value) in o.dates {
            repo_orders::set_text(&ctx.conn, id, col, Some(value)).unwrap();
        }
    }
    let id = |slug: &str| repo_orders::resolve(&ctx.conn, slug).unwrap().id;
    let soil = id("lake-sediment-paper-opt");
    packages::upsert(
        &ctx.conn,
        &packages::NewPackage {
            order_id: soil,
            package_id: "lake-sediment-paper-opt-v1.0.0",
            kind: PackageKind::Full,
            dir: "",
            manifest_path: "",
            zip_path: "",
            zip_sha256: None,
            file_count: Some(86),
            status: PackageStatus::Sent,
            checked_at: Some("2026-12-16T05:20:00Z"),
            sent_at: Some("2026-12-16T05:38:00Z"),
            channel: Some(Channel::Pan),
            uploader: Some("baidupcs"),
            remote_url: Some("https://pan.baidu.com/s/1AbCdEfGhIjKlMnOpQr_xYQ?pwd=x7k2"),
            short_url: None,
            expires_at: None,
            created_at: "2026-12-16T05:20:00Z",
        },
    )
    .unwrap();
    packages::upsert(
        &ctx.conn,
        &packages::NewPackage {
            order_id: soil,
            package_id: "lake-sediment-paper-opt-preview-2026-12-14",
            kind: PackageKind::Preview,
            dir: "",
            manifest_path: "",
            zip_path: "",
            zip_sha256: None,
            file_count: Some(1),
            status: PackageStatus::Sent,
            checked_at: Some("2026-12-14T09:40:00Z"),
            sent_at: Some("2026-12-14T10:00:00Z"),
            channel: Some(Channel::Oss),
            uploader: Some("s3:r2"),
            remote_url: Some("https://r2.example.com/soil-preview.pdf"),
            short_url: Some("https://go.jczhang.cc/4d5e6f70"),
            expires_at: None,
            created_at: "2026-12-14T09:40:00Z",
        },
    )
    .unwrap();
    // JOB.md of the selected order: its latest status entry and the open
    // client questions show in the expansion.
    let job = ctx
        .config
        .general
        .dev_root
        .join("lake-sediment-paper-opt/.gig");
    std::fs::create_dir_all(&job).unwrap();
    std::fs::write(
        job.join("JOB.md"),
        "# soil\n\n## Status\n\n- 2026-12-15: 预览已发送, 客户在核对矢量图\n- 2026-12-16: Uploaded lake-sediment-paper-opt-v1.0.0 (11.9 MiB, 86 files)\n\n## Client questions\n\n- 2026-12-16: 图 3 的色标要改成灰度吗?\n- 2026-12-16: 摘要字数是否超限?\n",
    )
    .unwrap();
    let sers = id("ftir-polymer-analysis");
    packages::upsert(
        &ctx.conn,
        &packages::NewPackage {
            order_id: sers,
            package_id: "ftir-polymer-analysis-delivery-2026-11-26",
            kind: PackageKind::Full,
            dir: "",
            manifest_path: "",
            zip_path: "",
            zip_sha256: None,
            file_count: Some(12),
            status: PackageStatus::Sent,
            checked_at: Some("2026-11-26T08:00:00Z"),
            sent_at: Some("2026-11-26T09:00:00Z"),
            channel: Some(Channel::Oss),
            uploader: Some("s3:r2"),
            remote_url: Some("https://r2.example.com/sers.zip"),
            short_url: Some("https://go.jczhang.cc/0a1b2c3d"),
            expires_at: None,
            created_at: "2026-11-26T08:00:00Z",
        },
    )
    .unwrap();
    // An extra file with a Short Link, and a scorecard for the paid order,
    // so Detail and History show them.
    artifacts::insert(
        &ctx.conn,
        &artifacts::NewArtifact {
            order_id: soil,
            local_path: Some("/home/jc/dev/lake-sediment-paper-opt/reviewer-response.pdf"),
            uploader: Some("s3:r2"),
            remote_url: Some("https://r2.example.com/reviewer-response.pdf"),
            short_url: Some("https://go.jczhang.cc/8f9e0d1c"),
            expires_at: None,
            uploaded_at: "2026-12-16T06:10:00Z",
        },
    )
    .unwrap();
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
    events::insert(
        &ctx.conn,
        soil,
        "preview_sent",
        Some("lake-sediment-paper-opt-preview-2026-12-14"),
        "2026-12-14T10:00:00Z",
    )
    .unwrap();
    events::insert(
        &ctx.conn,
        id("pump-full-hydraulics"),
        "check_rejected",
        Some("pump-full-hydraulics-preview: secrets in config/.env"),
        "2026-12-15T16:20:00Z",
    )
    .unwrap();
    for (slug, at, text) in [
        (
            "lake-sediment-paper-opt",
            "2026-12-16T05:40:00Z",
            "客户确认收到预览, 等待最终确认",
        ),
        (
            "pump-full-hydraulics",
            "2026-12-15T11:00:00Z",
            "分段水力参数表已对齐 v2 模型",
        ),
        (
            "music-education-review-paper",
            "2026-12-01T12:00:00Z",
            "asked whether the journal accepts English abstracts",
        ),
    ] {
        repo_orders::append_note(&ctx.conn, id(slug), at, text).unwrap();
    }
    // A checked package and a file to send, for the upload, sent and
    // artifact dialogs.
    let bllc = repo_orders::resolve(&ctx.conn, "pump-full-hydraulics").unwrap();
    let dev = PathBuf::from(bllc.dev_path.unwrap());
    let pkg = dev.join("delivery/pump-full-hydraulics-v2.1.0");
    std::fs::create_dir_all(&pkg).unwrap();
    std::fs::write(pkg.join("hydraulics-model.xlsx"), "model").unwrap();
    std::fs::write(pkg.join("README.pdf"), "readme").unwrap();
    package_service::build_package(
        &ctx,
        Some("pump-full-hydraulics"),
        "pump-full-hydraulics-v2.1.0",
        PackageKind::Full,
        true,
        &[],
    )
    .unwrap();
    std::fs::write(dev.join("segment-report.pdf"), "report").unwrap();
    let draft = drafts::new(
        &ctx,
        "pcb-defect-yolo",
        Some("PCB 缺陷检测 YOLO 模型训练与部署"),
        Some("/mnt/materials/pcb"),
        Some(ProjectType::CvMl),
    )
    .unwrap();
    ctx.conn
        .execute(
            "UPDATE drafts SET created_at = ?1 WHERE id = ?2",
            ["2026-12-12T09:00:00Z", &draft.draft.id.to_string()],
        )
        .unwrap();
    let notes = Path::new(&draft.draft.notes_dir).join("NOTES.md");
    let mut text = std::fs::read_to_string(&notes).unwrap();
    text.push_str("\n- 2026-12-12: 客户要 mAP@0.5 不低于 0.9, 部署到 Jetson Orin, 报价待定\n");
    std::fs::write(&notes, text).unwrap();
    ctx
}

// The dashboard over the fixture, its snapshots computed for TODAY, so key
// presses run through its own routing and refresh.
fn app_over(ctx: Ctx) -> App {
    let catalog = Catalog::load(&ctx.paths.themes_dir());
    App::new(
        ctx,
        &Tui::default(),
        Theme::GIG_DARK,
        catalog,
        ColorMode::TrueColor,
        Appearance::Dark,
        Calendar::Pinned {
            zone: Zone::utc(),
            today: TODAY.into(),
        },
    )
}

// The order with packages, JOB.md entries and client questions is
// selected, so its expansion shows every kind of line.
fn base_state(ctx: &Ctx, now: Instant) -> UiState {
    let data = Snapshot::load_at(ctx, &Zone::utc(), TODAY).unwrap();
    let soil = repo_orders::resolve(&ctx.conn, "lake-sediment-paper-opt").unwrap();
    UiState {
        data,
        selected: Some(soil.id),
        refreshed_at: now.checked_sub(Duration::from_secs(2)),
        theme_auto: true,
        ..UiState::default()
    }
}

// Keys through the app's routing from `ui`; gig-core calls run against
// the fixture. The frames are drawn at the fixture's `now`, so the refresh
// time `ui` started with stays.
fn drive(app: &mut App, ui: UiState, keys: &[KeyCode]) -> UiState {
    let refreshed_at = ui.refreshed_at;
    app.ui = ui;
    for &code in keys {
        let mods = match code {
            KeyCode::Char(c) if c.is_ascii_uppercase() => KeyModifiers::SHIFT,
            _ => KeyModifiers::NONE,
        };
        let outcome = app.ui.handle_key(KeyEvent::new(code, mods));
        if let Some(needs) = app.settle(outcome) {
            panic!("{code:?} asked for {needs:?}");
        }
    }
    let mut ui = std::mem::take(&mut app.ui);
    ui.refreshed_at = refreshed_at;
    ui
}

fn text(s: &str) -> Vec<KeyCode> {
    s.chars().map(KeyCode::Char).collect()
}

fn select(base: &UiState, slug: &str) -> UiState {
    let mut ui = base.clone();
    ui.selected = ui
        .data
        .orders
        .iter()
        .find(|r| r.order.slug == slug)
        .map(|r| r.order.id);
    ui
}

// The command menu and every numbered dialog, opened by their keys.
fn dialogs(app: &mut App, base: &UiState) -> Vec<(&'static str, &'static str, UiState)> {
    let queued = select(base, "kb-png-compress");
    let bllc = select(base, "pump-full-hydraulics");
    let report = "segment-report.pdf";
    let mut artifact = vec![KeyCode::Char('U')];
    artifact.extend(text(report));
    artifact.push(KeyCode::Enter);
    let mut cancel = vec![KeyCode::Char('x')];
    cancel.extend(text("客户改用自己的脚本, 不再需要压缩工具"));
    cancel.push(KeyCode::Enter);
    let mut discard = vec![KeyCode::Char('N')];
    discard.extend(text("pcb-defect"));
    discard.push(KeyCode::Esc);
    let mut out = vec![
        ("orders", "menu", drive(app, base.clone(), &text("/"))),
        (
            "orders",
            "dialog-start",
            drive(app, queued.clone(), &text("s")),
        ),
        (
            "orders",
            "dialog-paid",
            drive(app, base.clone(), &text("p")),
        ),
        ("orders", "dialog-cancel", drive(app, queued, &cancel)),
        (
            "orders",
            "dialog-archive",
            drive(app, select(base, "ftir-polymer-analysis"), &text("A")),
        ),
        (
            "orders",
            "dialog-upload-pick",
            drive(app, bllc.clone(), &text("u")),
        ),
        (
            "orders",
            "dialog-upload",
            drive(app, bllc.clone(), &text("u1")),
        ),
        (
            "orders",
            "dialog-sent",
            drive(app, bllc.clone(), &text("m1")),
        ),
        ("orders", "dialog-artifact", drive(app, bllc, &artifact)),
        (
            "orders",
            "dialog-discard",
            drive(app, base.clone(), &discard),
        ),
    ];
    for (_, name, ui) in &out[1..] {
        let d = ui
            .dialog
            .as_ref()
            .unwrap_or_else(|| panic!("{name}: no dialog, result {:?}", ui.result));
        assert!(!d.choices.is_empty(), "{name}");
    }
    // A command that does not apply, highlighted in the menu.
    let mut dim = drive(app, base.clone(), &text("/can"));
    dim.menu_row = 0;
    out.push(("orders", "menu-dim", dim));
    out
}

// The docked forms, opened by their keys and typed into: the new order
// and draft forms with a slug the snapshot already holds, a price and a
// scorecard gig-core's rules refuse, a note of three lines, and every
// other form as it opens.
fn forms(app: &mut App, base: &UiState) -> Vec<(&'static str, &'static str, UiState)> {
    let queued = select(base, "kb-png-compress");
    let bllc = select(base, "pump-full-hydraulics");
    let paid = select(base, "ftir-polymer-analysis");
    let mut new_error = vec![KeyCode::Char('N')];
    new_error.extend(text("lake-sediment-paper-opt"));
    new_error.push(KeyCode::Tab);
    new_error.extend(text("底泥金属模型二期"));
    let mut draft_error = vec![KeyCode::Char('D')];
    draft_error.extend(text("kb-png-compress"));
    draft_error.push(KeyCode::Tab);
    // A price below zero, then Enter past an empty reason submits.
    let mut price_error = vec![KeyCode::Char('$')];
    price_error.extend([KeyCode::Backspace; 12]);
    price_error.extend(text("-50"));
    price_error.extend([KeyCode::Enter, KeyCode::Enter]);
    let mut score_error = text("k");
    score_error.extend([KeyCode::Backspace, KeyCode::Char('-'), KeyCode::Char('2')]);
    score_error.extend([KeyCode::Tab, KeyCode::Backspace]);
    score_error.extend(text("some"));
    score_error.push(KeyCode::Tab);
    let mut note = vec![KeyCode::Char('n')];
    for (i, line) in [
        "客户确认矢量图已收到, 下周一回复期刊意见",
        "asked for the reviewer letter as a PDF",
        "next: grill the revision scope",
    ]
    .iter()
    .enumerate()
    {
        if i > 0 {
            note.push(KeyCode::Enter);
        }
        note.extend(text(line));
    }
    let mut change = vec![KeyCode::Char('c')];
    change.extend(text("分段水力参数改为按季节拟合"));
    change.push(KeyCode::Enter);
    change.extend(text("and export the fitted curves"));
    let mut cancel = vec![KeyCode::Char('x')];
    cancel.extend(text("客户改用自己的脚本"));
    let mut artifact = vec![KeyCode::Char('U')];
    artifact.extend(text("segment-report.pdf"));
    let mut promote = base.clone();
    promote.selected_draft = promote.data.open_drafts().next().map(|d| d.id);
    let out = vec![
        (
            "orders",
            "form-new-error",
            drive(app, base.clone(), &new_error),
        ),
        (
            "orders",
            "form-draft-error",
            drive(app, base.clone(), &draft_error),
        ),
        (
            "orders",
            "form-price-error",
            drive(app, base.clone(), &price_error),
        ),
        (
            "orders",
            "form-score-error",
            drive(app, paid.clone(), &score_error),
        ),
        ("orders", "form-note", drive(app, base.clone(), &note)),
        ("orders", "form-paid", drive(app, base.clone(), &text("p2"))),
        ("orders", "form-price", drive(app, base.clone(), &text("$"))),
        ("orders", "form-change", drive(app, bllc.clone(), &change)),
        ("orders", "form-score", drive(app, paid, &text("k"))),
        ("orders", "form-cancel", drive(app, queued, &cancel)),
        (
            "orders",
            "form-sent",
            drive(app, bllc.clone(), &text("m11")),
        ),
        ("orders", "form-artifact", drive(app, bllc, &artifact)),
        ("orders", "form-draft", drive(app, base.clone(), &text("D"))),
        ("orders", "form-promote", drive(app, promote, &text("P"))),
    ];
    for (_, name, ui) in &out {
        assert!(
            ui.form.is_some(),
            "{name}: no form, result {:?}, dialog {:?}",
            ui.result,
            ui.dialog
        );
    }
    let error = |i: usize, label: &str| {
        let form: &gig_tui::form::Form = out[i].2.form.as_ref().unwrap();
        form.field(label).unwrap().error.clone()
    };
    assert_eq!(
        error(0, "slug").as_deref(),
        Some("order slug lake-sediment-paper-opt already exists")
    );
    assert_eq!(
        error(1, "slug").as_deref(),
        Some("an order named kb-png-compress already exists")
    );
    assert_eq!(
        error(2, "amount").as_deref(),
        Some("price must not be negative")
    );
    assert_eq!(error(2, "reason").as_deref(), Some("reason is empty"));
    assert_eq!(
        error(3, "decisions").as_deref(),
        Some("decisions must not be negative")
    );
    assert_eq!(
        error(3, "repeat qs").as_deref(),
        Some("repeat_questions must be a whole number, got \"some\"")
    );
    assert_eq!(
        out[4].2.form.as_ref().unwrap().get("text").lines().count(),
        3
    );
    out
}

// Detail's dialogs, opened by Enter on a focused item: a sent package with
// its link, a checked one offering Upload, the same while an upload runs
// (no Upload, a warning fact), and a Delivery Artifact.
fn detail_dialogs(
    app: &mut App,
    base: &UiState,
    running: &Running,
) -> Vec<(&'static str, &'static str, UiState)> {
    let mut open = |ui: UiState, item: fn(&Item) -> bool| {
        let mut ui = drive(app, ui, &[KeyCode::Enter]);
        assert!(ui.detail_open);
        ui.detail.focus = ui
            .detail_items()
            .iter()
            .position(item)
            .expect("the item in Detail");
        ui.detail.follow = true;
        drive(app, ui, &[KeyCode::Enter])
    };
    let package = |i: &Item| matches!(i, Item::Package(_));
    let artifact = |i: &Item| matches!(i, Item::Artifact(_));
    let bllc = select(base, "pump-full-hydraulics");
    let mut busy = bllc.clone();
    busy.upload = Some(running.clone());
    let out = vec![
        ("detail", "dialog-package", open(base.clone(), package)),
        ("detail", "dialog-upload", open(bllc, package)),
        ("detail", "dialog-upload-busy", open(busy, package)),
        ("detail", "dialog-artifact", open(base.clone(), artifact)),
    ];
    let options = |ui: &UiState| -> Vec<String> {
        let d = ui.dialog.as_ref().expect("a dialog");
        d.choices.iter().map(|c| c.label.clone()).collect()
    };
    assert_eq!(options(&out[0].2), ["Copy link", "No"]);
    assert_eq!(options(&out[1].2), ["Upload", "Mark sent by hand", "No"]);
    assert_eq!(options(&out[2].2), ["Mark sent by hand", "No"]);
    let warned = out[2].2.dialog.as_ref().unwrap().facts.iter().any(|f| {
        f.label == Some("warning")
            && f.parts.iter().any(|(t, _)| {
                t == "one upload at a time: pump-full-hydraulics-v1.0.0 has not finished"
            })
    });
    assert!(warned, "{:?}", out[2].2.dialog);
    assert_eq!(
        out[3].2.dialog.as_ref().map(|d| d.title.as_str()),
        Some("Delivery artifact")
    );
    out
}

// The upload running in `uploads`: 34 of 80 MB after 12 seconds.
fn running_upload(now: Instant) -> Running {
    const MB: u64 = 1024 * 1024;
    let job = UploadJob::new(
        UploadKind::Package {
            slug: "pump-full-hydraulics".into(),
            package_id: "pump-full-hydraulics-v1.0.0".into(),
        },
        "s3:r2",
    );
    let mut running = Running::new(job, now - Duration::from_secs(12));
    running.sent = 34 * MB + MB / 5;
    running.total = 80 * MB;
    running
}

// An upload on the worker thread: the spinner row with its time and
// bytes, the quit dialog it brings up, and the result line of a Pan Share.
fn uploads(
    app: &mut App,
    base: &UiState,
    running: &Running,
) -> Vec<(&'static str, &'static str, UiState)> {
    let job = running.job.clone();
    let mut uploading = select(base, "pump-full-hydraulics");
    uploading.upload = Some(running.clone());
    let quit = drive(app, uploading.clone(), &text("q"));
    assert!(
        quit.dialog.as_ref().is_some_and(|d| d.quits()),
        "quit dialog"
    );
    let pan = Uploaded {
        what: "pump-full-hydraulics-v1.0.0".into(),
        order_status: Some(OrderStatus::Delivered),
        link: Some("https://pan.baidu.com/s/1AbCdEfGhIjKlMnOpQr_xYQ?pwd=x7k2".into()),
        pwd: Some("x7k2".into()),
        copied_to: None,
        not_recorded: None,
        warnings: vec![],
    };
    // The finished upload's link, taken by the clipboard.
    app.ui = base.clone();
    app.copied(Clip::Upload(job, Box::new(pan)), Ok(Copied::Clipboard));
    let uploaded = std::mem::take(&mut app.ui);
    // An artifact for an order no full package has delivered yet: the
    // line is amber with gig-core's own warning.
    let slug = "pump-full-hydraulics";
    let dev = repo_orders::resolve(&app.ctx.conn, slug)
        .unwrap()
        .dev_path
        .unwrap();
    let report = Path::new(&dev).join("segment-report.pdf");
    let dry = gig_core::services::artifacts::upload(
        &app.ctx,
        Some(slug),
        &report,
        false,
        &gig_core::delivery::DryRunUploader::default(),
    )
    .unwrap();
    assert_eq!(dry.warnings.len(), 1, "{:?}", dry.warnings);
    let art_job = UploadJob::new(
        UploadKind::Artifact {
            slug: slug.into(),
            path: report,
        },
        "s3:r2",
    );
    let art = Uploaded {
        what: "segment-report.pdf".into(),
        order_status: None,
        link: Some("https://go.jczhang.cc/0a1b2c3d".into()),
        pwd: None,
        copied_to: None,
        not_recorded: None,
        warnings: dry.warnings,
    };
    app.ui = select(base, slug);
    app.copied(Clip::Upload(art_job, Box::new(art)), Ok(Copied::Clipboard));
    let artifact = std::mem::take(&mut app.ui);
    vec![
        ("orders", "uploading", uploading),
        ("orders", "dialog-quit", quit),
        ("orders", "uploaded", uploaded),
        ("orders", "uploaded-artifact", artifact),
    ]
}

// Every view and dock state.
fn states(base: &UiState) -> Vec<(&'static str, &'static str, UiState)> {
    let mut out = Vec::new();
    for (name, view) in [
        ("orders", View::Orders),
        ("money", View::Money),
        ("history", View::History),
    ] {
        out.push((
            name,
            "normal",
            UiState {
                view,
                ..base.clone()
            },
        ));
    }
    let mut detail = base.clone();
    detail.open_detail();
    out.push(("detail", "normal", detail.clone()));
    // The focus on the second package's link, the page scrolled to it.
    let mut link = detail.clone();
    link.detail.focus = 3;
    link.detail.follow = true;
    out.push(("detail", "item-focus", link));
    let mut shortcuts = detail.clone();
    shortcuts.focus = Focus::Panel(Panel::Shortcuts);
    out.push(("detail", "shortcuts", shortcuts));
    // A quote draft's Detail: its NOTES.md.
    let mut draft_detail = base.clone();
    draft_detail.selected_draft = draft_detail.data.open_drafts().next().map(|d| d.id);
    draft_detail.open_detail();
    out.push(("detail", "draft", draft_detail));
    // After `/new`: the result line, and the files in the new order's
    // Detail.
    let mut created = base.clone();
    let tk = created
        .data
        .orders
        .iter()
        .find(|r| r.order.slug == "kb-png-compress")
        .map(|r| r.order.id)
        .unwrap();
    let new = actions::Created {
        order_id: tk,
        slug: "kb-png-compress".into(),
        files: [
            ".gig/JOB.md",
            ".gig/QUOTE.md",
            "AGENTS.md",
            "README.md",
            ".gitignore",
        ]
        .map(String::from)
        .to_vec(),
        warnings: vec![
            "cut ratio not given: recorded the default 0.6; QUOTE.md marks it (to fill) until JC states it".into(),
        ],
    };
    created.result = Some(new.result_line());
    created.show_created(new);
    out.push(("detail", "created", created));
    // Money with a month picked: its orders under the chart, the
    // selection on one of them.
    let mut month = UiState {
        view: View::Money,
        money_month: Some("2026-06".into()),
        ..base.clone()
    };
    month.selected = month
        .data
        .orders
        .iter()
        .find(|r| r.order.slug == "invoice-ocr-batch")
        .map(|r| r.order.id);
    out.push(("money", "month", month));
    let mut history = UiState {
        view: View::History,
        ..base.clone()
    };
    history.filters[View::History.index()] = "pa".into();
    out.push(("history", "filter", history));
    let mut settings = base.clone();
    let file = Config::default();
    settings.settings = Some(gig_tui::settings::Settings::new(
        Ok(file.clone()),
        &file,
        Path::new("/home/jc/.config/gig/config.toml"),
        Some(Path::new("/home/jc")),
    ));
    out.push(("settings", "normal", settings));
    // A quote draft selected: its material path and last NOTES.md line.
    let mut draft = base.clone();
    let id = draft.data.open_drafts().next().map(|d| d.id);
    draft.selected_draft = id;
    out.push(("orders", "draft", draft));
    // The selection low in the list, so it scrolls at 80x24.
    let mut scrolled = base.clone();
    scrolled.selected = scrolled
        .data
        .orders
        .iter()
        .find(|r| r.order.slug == "kb-png-compress")
        .map(|r| r.order.id);
    out.push(("orders", "scrolled", scrolled));
    let mut filter = base.clone();
    filter.focus = Focus::Input(InputMode::Filter);
    filter.filters[0] = "pa".into();
    out.push(("orders", "filter", filter));
    let mut command = base.clone();
    command.focus = Focus::Input(InputMode::Command);
    command.command = "/pa".into();
    out.push(("orders", "command", command));
    let mut shortcuts = base.clone();
    shortcuts.focus = Focus::Panel(Panel::Shortcuts);
    out.push(("orders", "shortcuts", shortcuts));
    let mut done = base.clone();
    done.result = Some(ResultLine::done("copied").with_link("https://go.jczhang.cc/0a1b2c3d"));
    out.push(("orders", "done", done));
    let mut refused = base.clone();
    refused.result = Some(ResultLine::refused(
        "invalid_state: invalid state: paid needs delivered, order is queued",
    ));
    out.push(("orders", "refused", refused));
    let mut warning = base.clone();
    warning.result = Some(ResultLine::warning(
        "[tui] light is ignored: theme = \"auto\" follows the terminal, theme_light names its light theme",
    ));
    out.push(("orders", "warning", warning));
    let mut busy = base.clone();
    busy.busy = Some(Busy {
        text: "checking the package\u{2026}".into(),
        since: Instant::now(),
    });
    busy.result = Some(ResultLine::done("added a note to lake-sediment-paper-opt"));
    out.push(("orders", "busy", busy));
    out
}

fn render(state: &UiState, theme: &Theme, w: u16, h: u16, now: Instant) -> Buffer {
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    let icons = Icons::new(true);
    term.draw(|f| {
        ui::draw(
            f,
            &RenderCx {
                state,
                theme,
                icons: &icons,
                now,
            },
        )
    })
    .unwrap();
    term.backend().buffer().clone()
}

fn hex(c: Color, fallback: Color) -> String {
    match c {
        Color::Rgb(r, g, b) => format!("#{r:02x}{g:02x}{b:02x}"),
        _ => match fallback {
            Color::Rgb(r, g, b) => format!("#{r:02x}{g:02x}{b:02x}"),
            _ => "#000000".into(),
        },
    }
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

const CELL_W: f32 = 9.0;
const CELL_H: f32 = 19.0;
const BASELINE: f32 = 14.5;

fn to_svg(buf: &Buffer, theme: &Theme) -> String {
    let a = buf.area;
    let page = hex(theme.bg, theme.bg);
    let mut out = format!(
        "<svg xmlns='http://www.w3.org/2000/svg' width='{}' height='{}' font-family=\"JetBrainsMono Nerd Font Mono, LXGW WenKai Mono, monospace\" font-size='15'>\n<rect width='100%' height='100%' fill='{page}'/>\n",
        f32::from(a.width) * CELL_W,
        f32::from(a.height) * CELL_H,
    );
    let mut texts = String::new();
    for y in 0..a.height {
        let mut x = 0;
        while x < a.width {
            let c = &buf[(x, y)];
            let sym = c.symbol();
            let cells = width(sym).max(1) as u16;
            let (px, py) = (f32::from(x) * CELL_W, f32::from(y) * CELL_H);
            let bg = hex(c.bg, theme.bg);
            if bg != page {
                out.push_str(&format!(
                    "<rect x='{px}' y='{py}' width='{}' height='{}' fill='{bg}'/>\n",
                    f32::from(cells) * CELL_W + 0.5,
                    CELL_H + 0.5,
                ));
            }
            if !sym.trim().is_empty() {
                let fg = hex(c.fg, theme.text);
                let box_glyph = matches!(sym.chars().next(), Some('\u{2500}'..='\u{259f}'));
                // Text runs leave gaps between glyphs; blocks are cell
                // fills.
                if box_glyph {
                    // Lines stretched to the cell, so frames join.
                    texts.push_str(&draw_box(sym, px, py, &fg));
                } else {
                    let mut attrs = format!("fill='{fg}'");
                    if c.modifier.contains(Modifier::BOLD) {
                        attrs.push_str(" font-weight='bold'");
                    }
                    if c.modifier.contains(Modifier::UNDERLINED) {
                        attrs.push_str(" text-decoration='underline'");
                    }
                    texts.push_str(&format!(
                        "<text x='{px}' y='{}' {attrs}>{}</text>\n",
                        py + BASELINE,
                        esc(sym)
                    ));
                }
            }
            x += cells;
        }
    }
    out.push_str(&texts);
    out.push_str("</svg>\n");
    out
}

fn draw_box(sym: &str, x: f32, y: f32, col: &str) -> String {
    let (cw, ch) = (CELL_W, CELL_H);
    let (mx, my) = (x + cw / 2.0, y + ch / 2.0);
    let line = |x1: f32, y1: f32, x2: f32, y2: f32| {
        format!(
            "<line x1='{x1}' y1='{y1}' x2='{x2}' y2='{y2}' stroke='{col}' stroke-width='1.2'/>\n"
        )
    };
    let arc =
        |d: String| format!("<path d='{d}' fill='none' stroke='{col}' stroke-width='1.2'/>\n");
    let r = cw / 2.0;
    match sym {
        "\u{2500}" => line(x, my, x + cw, my),
        "\u{2502}" => line(mx, y, mx, y + ch),
        "\u{2514}" => format!("{}{}", line(mx, y, mx, my), line(mx, my, x + cw, my)),
        "\u{256d}" => arc(format!(
            "M {} {my} A {r} {r} 0 0 0 {mx} {} L {mx} {}",
            x + cw,
            my + r,
            y + ch
        )),
        "\u{256e}" => arc(format!(
            "M {x} {my} A {r} {r} 0 0 1 {mx} {} L {mx} {}",
            my + r,
            y + ch
        )),
        "\u{2570}" => arc(format!(
            "M {mx} {y} L {mx} {} A {r} {r} 0 0 0 {} {my}",
            my - r,
            x + cw
        )),
        "\u{256f}" => arc(format!(
            "M {mx} {y} L {mx} {} A {r} {r} 0 0 1 {x} {my}",
            my - r
        )),
        // Lower eighths `▁`..`█` (the chart): a fill from the bottom.
        s if ('\u{2581}'..='\u{2588}').contains(&s.chars().next().unwrap_or(' ')) => {
            let k = s.chars().next().map_or(0, |c| c as u32 - 0x2580) as f32;
            let h = ch * k / 8.0;
            format!(
                "<rect x='{x}' y='{}' width='{}' height='{}' fill='{col}'/>\n",
                y + ch - h,
                cw + 0.5,
                h + 0.5
            )
        }
        "\u{258c}" => format!(
            "<rect x='{x}' y='{y}' width='{}' height='{}' fill='{col}'/>\n",
            cw * 0.5,
            ch + 0.5
        ),
        "\u{258e}" => format!(
            "<rect x='{x}' y='{y}' width='{}' height='{}' fill='{col}'/>\n",
            cw * 0.25,
            ch + 0.5
        ),
        _ => format!(
            "<text x='{x}' y='{}' fill='{col}'>{}</text>\n",
            y + BASELINE,
            esc(sym)
        ),
    }
}

fn shots_dir() -> PathBuf {
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"));
    target.join("tui-shots")
}

// The archive dialog prints the fixture's paths: a fixed root keeps the
// artifact the same from run to run. Stable per checkout, so two worktrees
// never share it.
fn fixed_root() -> PathBuf {
    let mut h: u32 = 0x811c_9dc5;
    for b in env!("CARGO_MANIFEST_DIR").bytes() {
        h = (h ^ u32::from(b)).wrapping_mul(0x0100_0193);
    }
    let root = std::env::temp_dir().join(format!("gig-tui-shots-{h:08x}"));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

#[test]
fn shots_of_every_view_and_dock_state() {
    let root = fixed_root();
    let mut app = app_over(fixture(&root));
    let now = Instant::now();
    let base = base_state(&app.ctx, now);
    let running = running_upload(now);
    assert!(
        base.data.orders.len() == ORDERS.len() && base.data.open_drafts().count() == 1,
        "fixture loaded"
    );
    let out = shots_dir();
    std::fs::create_dir_all(&out).unwrap();
    let mut written = 0;
    let all: Vec<_> = states(&base)
        .into_iter()
        .chain(dialogs(&mut app, &base))
        .chain(forms(&mut app, &base))
        .chain(uploads(&mut app, &base, &running))
        .chain(detail_dialogs(&mut app, &base, &running))
        .collect();
    let count = all.len();
    for (view, state_name, state) in all {
        for theme in [Theme::GIG_DARK, Theme::GIG_LIGHT] {
            for (w, h) in SIZES {
                let buf = render(&state, &theme, w, h, now);
                let header: String = (0..w).map(|x| buf[(x, 0)].symbol()).collect();
                assert!(header.contains("gig"), "{view}-{state_name}: {header}");
                let svg = to_svg(&buf, &theme);
                let path = out.join(format!("{view}-{state_name}-{}-{w}x{h}.svg", theme.name));
                std::fs::write(&path, svg).unwrap();
                written += 1;
            }
        }
    }
    assert_eq!(written, count * 2 * SIZES.len());
    // The theme picker docked, previewing the theme it is drawn in: in
    // auto mode it writes that appearance's slot; from Settings' theme row
    // it writes `tui.theme` and starts with `auto`.
    let catalog = gig_tui::themes::Catalog::load(&root);
    for theme in [Theme::GIG_DARK, Theme::GIG_LIGHT] {
        let slot = if theme.name == "gig-dark" {
            "tui.theme_dark"
        } else {
            "tui.theme_light"
        };
        let mode = gig_tui::theme::ColorMode::TrueColor;
        let picker = gig_tui::picker::Picker::new(&catalog, &theme.name, slot, mode, None);
        let mut orders = base.clone();
        orders.picker = Some(picker);
        let mut settings = base.clone();
        let file = Config::default();
        settings.settings = Some(gig_tui::settings::Settings::new(
            Ok(file.clone()),
            &file,
            Path::new("/home/jc/.config/gig/config.toml"),
            Some(Path::new("/home/jc")),
        ));
        let mut p = gig_tui::picker::Picker::new(&catalog, "auto", "tui.theme", mode, Some(&theme));
        p.cursor = 0;
        settings.picker = Some(p);
        for (view, state) in [("orders", orders), ("settings", settings)] {
            for (w, h) in SIZES {
                let buf = render(&state, &theme, w, h, now);
                let path = out.join(format!("{view}-picker-{}-{w}x{h}.svg", theme.name));
                std::fs::write(&path, to_svg(&buf, &theme)).unwrap();
            }
        }
    }
    // Orders where the tiles fold into the header: Compact, and under 24
    // rows.
    let orders = UiState {
        view: View::Orders,
        ..base.clone()
    };
    for theme in [Theme::GIG_DARK, Theme::GIG_LIGHT] {
        for (w, h) in FOLDED {
            let buf = render(&orders, &theme, w, h, now);
            let path = out.join(format!("orders-normal-{}-{w}x{h}.svg", theme.name));
            std::fs::write(&path, to_svg(&buf, &theme)).unwrap();
        }
    }
}
