//! The screenshots of the README, drawn headless from made-up mainnet data:
//!
//! ```sh
//! cargo test --no-default-features --features mainnet readme_screenshots -- --ignored
//! ```
//!
//! They are written to `docs/screenshots/`, each at a phone and a desktop size.

use std::{cell::RefCell, collections::BTreeMap, rc::Rc, time::Duration};

use base64::Engine;
use freya::{prelude::*, router::*};
use freya_hypereffect::{ClientHost, SharedHost};

use crate::{
    app::{Route, wallet_theme},
    ark::{HistoryEntry, Server, Snapshot, TxKind, Vtxo, VtxoStatus},
    cassis::{
        CassisInfo,
        store::{Direction, Order, PaymentStatus},
    },
    price::Prices,
    screens::{DemoOrder, DemoOrders, PendingOrder},
    state::{Currency, Settings},
    ui::Memos,
    wallet::{Status, use_fake_wallet},
};

const NIMBUS: &str = "Nimbus Cloud";
const JONAS: &str = "Jonas Weber";
const ANGELINA: &str = "Angelina Ruiz";
const NIMBUS_ENDPOINT: &str = "8c41f0e27a9b3d56c1e48f2a07b9d63e5f1a2c84b7e09d3f6a5c2b1e8d7f4a90";
const PAY_ADDRESS: &str =
    "ark1qq6x0z7m4k2w8c5n3v9p1s7d4f6g8h2j5l0t3r6y9u2e4i7o0a3s6d9f2g5h8j1k4l7z0x3c6v9b2n5m8";

/// The screens to draw; each is drawn at both sizes.
#[derive(Clone, Copy, PartialEq)]
enum Scene {
    Pay,
    Home,
    Activity,
    Order,
}

const SCENES: [(Scene, &str); 4] = [
    (Scene::Pay, "pay"),
    (Scene::Home, "home"),
    (Scene::Activity, "activity"),
    (Scene::Order, "order"),
];

/// Logical sizes, drawn at twice the pixels.
const SIZES: [(&str, f32, f32); 2] = [("mobile", 390., 844.), ("desktop", 1200., 800.)];
const SCALE: f64 = 2.;

#[test]
#[ignore = "writes the README screenshots"]
fn readme_screenshots() {
    crate::storage::set_data_dir(std::env::temp_dir().join("caskade-screenshots"));
    let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/screenshots");
    std::fs::create_dir_all(&out).unwrap();
    for (scene, name) in SCENES {
        for (size, width, height) in SIZES {
            let app = move || shot(scene);
            let (mut runner, _) = freya_testing::TestingRunner::new(
                app,
                Size2D::new(width * SCALE as f32, height * SCALE as f32),
                |_| {},
                SCALE,
            );
            runner.sync_and_update();
            // images are decoded in the background
            runner.poll(Duration::from_millis(50), Duration::from_millis(1500));
            runner.sync_and_update();
            runner.render_to_file(out.join(format!("{name}-{size}.png")));
        }
    }
}

fn shot(scene: Scene) -> Element {
    let settings = use_state(|| Settings {
        currency: Currency::Usd,
        ..Settings::new()
    });
    let dark = settings.peek().dark_mode;
    use_init_theme(move || wallet_theme(dark));
    use_provide_context(move || settings);
    let pending = use_state(|| None);
    use_provide_context(move || PendingOrder(pending));
    let memos = use_state(memos);
    use_provide_context(move || Memos(memos));
    use_provide_context(|| DemoOrders(orders()));
    let prices = Prices::of(Currency::Usd, 96_420.);

    use_fake_wallet(Status::Ready, Some(snapshot()), prices);
    let host: SharedHost = use_hook(|| {
        let mut host = ClientHost::new(|_| {});
        host.receive(renewal_page().as_bytes());
        Rc::new(RefCell::new(host))
    });
    use_provide_context(move || DemoOrder {
        name: NIMBUS.to_string(),
        endpoint: NIMBUS_ENDPOINT.to_string(),
        host: host.clone(),
    });
    let route = match scene {
        Scene::Pay => Route::Pay {
            kind: "ark".to_string(),
            address: PAY_ADDRESS.to_string(),
            amount: 21_000,
        },
        Scene::Home => Route::Home,
        Scene::Activity => Route::Activity,
        Scene::Order => Route::Order,
    };
    Router::<Route>::new(move || RouterConfig::default().with_initial_path(route.clone()))
        .into_element()
}

fn now() -> i64 {
    jiff::Timestamp::now().as_second()
}

/// A transaction id: made up, but the same every time for the same `seed`.
fn txid(seed: u8) -> String {
    (0..32u8)
        .map(|i| {
            format!(
                "{:02x}",
                i.wrapping_mul(37).wrapping_add(seed.wrapping_mul(91))
            )
        })
        .collect()
}

fn snapshot() -> Snapshot {
    let now = now();
    let vtxo = |seed, amount_sat, age_days: i64| Vtxo {
        outpoint: format!("{}:0", txid(seed)),
        amount_sat,
        created_at: now - age_days * 86_400,
        expires_at: now + (30 - age_days) * 86_400,
        status: VtxoStatus::Confirmed,
    };
    let vtxos = vec![vtxo(200, 1_032_000, 4), vtxo(201, 152_310, 1)];
    Snapshot {
        pre_confirmed_sat: 0,
        confirmed_sat: vtxos.iter().map(|v| v.amount_sat).sum(),
        recoverable_sat: 0,
        boarding_sat: 0,
        claimable_sat: 0,
        onchain_sat: 0,
        vtxos,
        boarding: Vec::new(),
        exits: Vec::new(),
        history: history(),
        ark_address: String::new(),
        boarding_address: String::new(),
        onchain_address: String::new(),
        server: Server {
            version: "0.8.0".to_string(),
            dust_sat: 330,
            session_duration_secs: 30,
            vtxo_min_sat: None,
            utxo_min_sat: None,
            boarding_exit_delay: None,
            unilateral_exit_delay: None,
        },
    }
}

/// The session of the order the payment `seed` was made in.
fn session(seed: u8) -> String {
    txid(seed.wrapping_add(50))
}

/// A Cassis payment the wallet sent, `hours` ago.
fn paid(seed: u8, hours: i64, sat: u64, peer: &str, description: &str) -> HistoryEntry {
    HistoryEntry {
        txid: txid(seed),
        kind: TxKind::Ark,
        amount_sat: -(sat as i64 + 2),
        time: Some(now() - hours * 3600),
        pending: false,
        cassis: Some(CassisInfo {
            payment_hash: txid(seed.wrapping_add(100)),
            direction: Direction::Sent,
            status: PaymentStatus::Done,
            amount_sat: sat,
            fee_sat: 2,
            description: Some(description.to_string()),
            invoice: None,
            peer: Some(peer.to_string()),
            error: None,
            refund: false,
            cop_session: Some(session(seed)),
            txid: Some(txid(seed)),
            refund_txid: None,
            refund_at: None,
            htlc_pending: false,
            likely_failed: false,
            expires_at: 0,
            route: Vec::new(),
            failed_hop: None,
            hop_error: None,
            payer_note: None,
        }),
    }
}

fn ark(seed: u8, hours: i64, kind: TxKind, amount_sat: i64) -> HistoryEntry {
    HistoryEntry {
        txid: txid(seed),
        kind,
        amount_sat,
        time: Some(now() - hours * 3600),
        pending: false,
        cassis: None,
    }
}

fn history() -> Vec<HistoryEntry> {
    vec![
        paid(1, 1, 21_000, NIMBUS, "Pro plan, December"),
        paid(9, 3, 8_200, ANGELINA, "Cinema tickets"),
        paid(2, 5, 6_400, "Lighthouse Coffee", "2 flat whites, table 4"),
        ark(3, 26, TxKind::Ark, 250_000),
        ark(4, 49, TxKind::Ark, -40_000),
        paid(10, 60, 480_000, JONAS, "Rent, December"),
        paid(
            5,
            73,
            18_900,
            "Satoshi's Bookshop",
            "The Bitcoin Standard, paperback",
        ),
        paid(6, 120, 3_000, "Relay Radio", "Listener support, November"),
        ark(7, 170, TxKind::Boarding, 1_000_000),
        paid(8, 240, 54_000, "Alpine Rail", "Zürich → Chur, 2nd class"),
    ]
}

/// The user's own notes, on some of [`history`].
fn memos() -> BTreeMap<String, String> {
    BTreeMap::from([
        (txid(3), "Sold my old bike".to_string()),
        (txid(9), "Cinema tickets".to_string()),
        (txid(10), "Rent, my half".to_string()),
        (txid(5), "Birthday present for dad".to_string()),
    ])
}

/// The orders [`history`]'s Cassis payments were made in: who the servers said they were.
fn orders() -> Vec<Order> {
    let order = |seed: u8, name: &str, icon: String| Order {
        session: session(seed),
        uri: format!("cop://{}", txid(seed.wrapping_add(150))),
        name: Some(name.to_string()),
        description: None,
        icon: Some(icon),
        last_opened: 0,
        single_use: false,
    };
    vec![
        order(1, NIMBUS, png(include_bytes!("nimbus.png"))),
        // Friends' own wallets, whose links show their names and pictures.
        order(9, ANGELINA, jpeg(include_bytes!("angelina.jpg"))),
        order(10, JONAS, jpeg(include_bytes!("jonas.jpg"))),
        order(
            2,
            "Lighthouse Coffee",
            png(include_bytes!("lighthouse.png")),
        ),
        order(5, "Satoshi's Bookshop", png(include_bytes!("bookshop.png"))),
        order(6, "Relay Radio", png(include_bytes!("radio.png"))),
        order(8, "Alpine Rail", png(include_bytes!("rail.png"))),
    ]
}

fn png(bytes: &[u8]) -> String {
    data_url("image/png", bytes)
}

fn jpeg(bytes: &[u8]) -> String {
    data_url("image/jpeg", bytes)
}

fn data_url(mime: &str, bytes: &[u8]) -> String {
    format!(
        "data:{mime};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    )
}

/// What Nimbus Cloud's server streams for a customer whose subscription is about to renew.
fn renewal_page() -> String {
    let logo = png(include_bytes!("nimbus.png"));
    let mut lines = vec![
        format!(
            "metadata {}",
            hypereffect::json!({
                "name": NIMBUS,
                "description": "Servers, storage and backups, paid by the month",
                "icon": logo,
            })
        ),
        r#"signal {"period":"month","remind":true}"#.to_string(),
    ];
    let mut el = |body: hypereffect::Value| lines.push(format!("element {body}"));
    use hypereffect::json;
    el(json!({"id": "root", "type": "column"}));

    el(json!({"id": "who", "type": "row", "parent": "root", "align": "center"}));
    el(
        json!({"id": "who-name", "type": "text", "parent": "who", "variant": "h3",
        "text": "Workshop"}),
    );
    el(
        json!({"id": "who-state", "type": "badge", "parent": "who", "variant": "success",
        "text": "Active"}),
    );

    el(
        json!({"id": "soon", "type": "notice", "parent": "root", "variant": "warning",
        "title": "Your plan renews in 7 days",
        "text": "Pay for the next period to keep your 3 servers running."}),
    );

    el(json!({"id": "plan", "type": "card", "parent": "root", "title": "Current plan"}));
    el(json!({"id": "plan-head", "type": "row", "parent": "plan", "align": "center"}));
    el(
        json!({"id": "plan-logo", "type": "image", "parent": "plan-head", "variant": "avatar",
        "src": logo, "alt": NIMBUS}),
    );
    el(json!({"id": "plan-text", "type": "column", "parent": "plan-head", "gap": "none"}));
    el(
        json!({"id": "plan-name", "type": "text", "parent": "plan-text", "variant": "h2",
        "text": "Pro"}),
    );
    el(
        json!({"id": "plan-spec", "type": "text", "parent": "plan-text", "variant": "caption",
        "text": "3 servers · 4 vCPU · 8 GB RAM each"}),
    );
    el(json!({"id": "plan-until", "type": "text", "parent": "plan",
        "text": "Paid until December 2, 2026"}));
    el(
        json!({"id": "plan-storage", "type": "progress", "parent": "plan", "value": 0.71,
        "label": "Storage: 142 of 200 GB"}),
    );
    el(
        json!({"id": "plan-traffic", "type": "progress", "parent": "plan", "value": 0.24,
        "label": "Traffic this month: 1.2 of 5 TB"}),
    );

    el(
        json!({"id": "period", "type": "select", "parent": "root", "variant": "segmented",
        "label": "Renew for", "bind": "period", "options": [
            {"value": "month", "label": "1 month"},
            {"value": "quarter", "label": "3 months −5%"},
            {"value": "year", "label": "1 year −15%"},
        ]}),
    );

    el(json!({"id": "sum", "type": "card", "parent": "root", "title": "Summary"}));
    el(json!({"id": "sum-1", "type": "row", "parent": "sum"}));
    el(json!({"id": "sum-1a", "type": "text", "parent": "sum-1", "text": "Pro, 1 month"}));
    el(json!({"id": "sum-1b", "type": "text", "parent": "sum-1", "text": "21,000 sats"}));
    el(json!({"id": "sum-line", "type": "divider", "parent": "sum"}));
    el(json!({"id": "sum-3", "type": "row", "parent": "sum"}));
    el(
        json!({"id": "sum-3a", "type": "text", "parent": "sum-3", "variant": "h3",
        "text": "Total"}),
    );
    el(
        json!({"id": "sum-3b", "type": "text", "parent": "sum-3", "variant": "h3",
        "text": "21,000 sats"}),
    );

    el(
        json!({"id": "remind", "type": "checkbox", "parent": "root", "bind": "remind",
        "label": "Remind me a week before each renewal"}),
    );
    el(json!({"id": "act", "type": "row", "parent": "root"}));
    el(
        json!({"id": "act-cancel", "type": "button", "parent": "act", "variant": "plain",
        "label": "Cancel plan"}),
    );
    el(
        json!({"id": "act-pay", "type": "button", "parent": "act", "variant": "primary",
        "label": "Renew for 21,000 sats"}),
    );
    lines.join("\n") + "\n"
}
