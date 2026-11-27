//! What the wallet keeps of Cassis besides the node's own database: the payments as the history
//! shows them, the order flows it opened and the COP URIs it can start flows from. They live in
//! `caskade.json` next to the node's database; the last screen of each flow has a file of its own
//! in `orders/`, as it changes much more often.

use std::{
    collections::{BTreeMap, HashSet},
    sync::Mutex,
};

use bitcoin::hashes::{Hash, sha256};
use cassis_core::{XOnlyPubKey, protocol::Invoice, routing};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::watch;

use crate::{format::shorten, storage};

/// How many of the latest transactions of the history, Ark and Cassis alike, keep the order flows
/// they were paid in.
pub const KEPT_TRANSACTIONS: usize = 500;
/// How many of the other order flows are kept to be reopened.
const MAX_ORDERS: usize = 20;
/// How many COP URIs are kept to start flows from.
const MAX_URIS: usize = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Direction {
    Sent,
    Received,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PaymentStatus {
    Pending,
    Done,
    Failed,
}

/// A hop of the route a payment was sent over.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RouteHop {
    /// The router's node key.
    pub node: String,
    pub from: String,
    pub to: String,
    pub fee_base_msat: u64,
    pub fee_ppm: u64,
    /// The name the router published, once it is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl RouteHop {
    /// The router's key. Earlier versions kept it as `<pk=hex>`.
    pub fn router_key(&self) -> Option<XOnlyPubKey> {
        let hex = self.node.trim_start_matches("<pk=").trim_end_matches('>');
        hex.parse().ok()
    }

    /// The name the router published, or else the one made up from its key.
    pub fn router_name(&self) -> String {
        self.name
            .clone()
            .unwrap_or_else(|| match self.router_key() {
                Some(key) => routing::autoname(&key),
                None => shorten(&self.node, 6, 6),
            })
    }
}

/// What each hop of `route` charged to carry `amount_msat` to the payee. A hop is paid on what it
/// forwards, so this works back from the payee.
pub fn hop_fees_msat(route: &[RouteHop], amount_msat: u64) -> Vec<u64> {
    let mut forwarded = amount_msat;
    let mut fees = vec![0; route.len()];
    for (fee, hop) in fees.iter_mut().zip(route).rev() {
        *fee = routing::fee_msat(hop.fee_base_msat, hop.fee_ppm, forwarded);
        forwarded = forwarded.saturating_add(*fee);
    }
    fees
}

/// An invoice as the history keeps it. Invoices never change for a payment, so their hash is
/// enough to compare them by.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StoredInvoice(pub Invoice);

impl PartialEq for StoredInvoice {
    fn eq(&self, other: &Self) -> bool {
        self.0.body.payment_hash == other.0.body.payment_hash
    }
}

/// A payment on Cassis, sent or received.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Payment {
    pub payment_hash: String,
    pub direction: Direction,
    /// What the invoice is for.
    pub amount_sat: u64,
    /// What was locked to pay it, routing fees included. Zero for received payments.
    #[serde(default)]
    pub locked_sat: u64,
    pub description: Option<String>,
    /// The invoice the payment is for, as it was received.
    #[serde(default)]
    pub invoice: Option<StoredInvoice>,
    /// Who it is paid to or received from, as the server called itself.
    pub peer: Option<String>,
    /// The order flow it was paid in.
    pub cop_session: Option<String>,
    pub status: PaymentStatus,
    pub error: Option<String>,
    pub created_at: u64,
    pub expires_at: u64,
    #[serde(default)]
    pub settled_at: Option<u64>,
    /// The Ark transaction that locked it (sent) or claimed it (received).
    #[serde(default)]
    pub txid: Option<String>,
    /// The Ark transaction that took a failed payment back.
    #[serde(default)]
    pub refund_txid: Option<String>,
    /// When the HTLC a sent payment locked can be taken back, if the payee never claims it.
    #[serde(default)]
    pub refund_at: Option<u64>,
    /// The route it was sent over: empty when it was direct, or never got one.
    #[serde(default)]
    pub route: Vec<RouteHop>,
    /// The position in `route` of the hop a failed payment stopped at, when a hop is to blame.
    #[serde(default)]
    pub failed_hop: Option<u32>,
    /// What the failed hop did.
    #[serde(default)]
    pub hop_error: Option<String>,
    /// The hops attempts to pay it failed at, which the next attempt routes around.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed_hops: Vec<RouteHop>,
    /// What came with it besides the invoice.
    #[serde(default, skip_serializing_if = "Extras::is_empty")]
    pub extras: Extras,
}

/// What a payment brought besides its invoice.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Extras {
    /// The note the payer left on the payment portal's page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl Extras {
    pub fn is_empty(&self) -> bool {
        self.note.is_none()
    }
}

impl Payment {
    pub fn fee_sat(&self) -> u64 {
        self.locked_sat.saturating_sub(self.amount_sat)
    }

    /// Whether the attempt to pay it reported an error after locking its coins: the payee can
    /// still claim them until they are taken back.
    pub fn likely_failed(&self) -> bool {
        self.status == PaymentStatus::Pending && self.error.is_some()
    }

    /// Whether it locked coins in an HTLC that is neither claimed nor taken back yet.
    pub fn htlc_pending(&self) -> bool {
        self.direction == Direction::Sent
            && self.txid.is_some()
            && self.refund_txid.is_none()
            && self.status != PaymentStatus::Done
    }
}

/// An order flow, to be reopened with the same session.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Order {
    pub session: String,
    pub uri: String,
    /// What the server calls itself, else what the URI said.
    pub name: Option<String>,
    /// What the server says it does.
    #[serde(default)]
    pub description: Option<String>,
    /// The URL of its icon, as the server gave it.
    #[serde(default)]
    pub icon: Option<String>,
    pub last_opened: u64,
    /// The server said its URI starts one flow only (`single_use`): scanning it again reopens
    /// this one.
    #[serde(default)]
    pub single_use: bool,
}

/// A COP URI new flows can be started from: its server sent metadata and did not say the URI
/// starts one flow only. What it said of itself is the first metadata it sent, filled in with
/// what later ones add.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KnownUri {
    pub uri: String,
    /// What the user named it, over what the server calls itself.
    #[serde(default)]
    pub label: Option<String>,
    /// The user took it off the list. Opening it again puts it back.
    #[serde(default)]
    pub hidden: bool,
    pub name: Option<String>,
    pub description: Option<String>,
    /// The URL of its icon, as the server gave it.
    pub icon: Option<String>,
    pub last_opened: u64,
}

/// The last screen of an order flow, to show when its server no longer has it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    /// The resolved element tree, as hypereffect serializes it.
    pub tree: Value,
    /// The signals the controls of the tree show, by path.
    pub values: BTreeMap<String, Value>,
    pub taken_at: u64,
}

#[derive(Default, Serialize, Deserialize)]
struct Contents {
    #[serde(default)]
    payments: Vec<Payment>,
    #[serde(default)]
    orders: Vec<Order>,
    #[serde(default)]
    uris: Vec<KnownUri>,
}

pub struct Store {
    /// The file, relative to the data directory.
    file: String,
    /// Where the snapshots are, relative to the data directory.
    snapshots: String,
    contents: Mutex<Contents>,
    /// The order flows of the latest [`KEPT_TRANSACTIONS`] transactions, once the history was
    /// read. Until then the flows of all payments are.
    recent: Mutex<Option<HashSet<String>>>,
    /// Told of each change to the payments.
    payments_changed: watch::Sender<()>,
}

impl Store {
    pub fn load(file: String) -> Self {
        let mut contents = storage::read(&file)
            .and_then(|text| match serde_json::from_str(&text) {
                Ok(contents) => Some(contents),
                Err(e) => {
                    log::warn!("could not read {file}: {e}");
                    None
                }
            })
            .unwrap_or_default();
        // URIs learned before their server's icon, description or name was kept take them from
        // the flows saved for the same URI.
        backfill(&mut contents);
        let snapshots = match file.rsplit_once('/') {
            Some((dir, _)) => format!("{dir}/orders"),
            None => "orders".to_string(),
        };
        Self {
            file,
            snapshots,
            contents: Mutex::new(contents),
            recent: Mutex::new(None),
            payments_changed: watch::Sender::new(()),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Contents> {
        self.contents.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn change(&self, edit: impl FnOnce(&mut Contents)) {
        let mut contents = self.lock();
        edit(&mut contents);
        match serde_json::to_string(&*contents) {
            Ok(text) => {
                if let Err(e) = storage::write_private(&self.file, &text) {
                    log::warn!("could not save {}: {e}", self.file);
                }
            }
            Err(e) => log::warn!("could not encode {}: {e}", self.file),
        }
    }

    /// Changes each time a payment is added or edited.
    pub fn watch_payments(&self) -> watch::Receiver<()> {
        self.payments_changed.subscribe()
    }

    pub fn payments(&self) -> Vec<Payment> {
        self.lock().payments.clone()
    }

    pub fn payment(&self, payment_hash: &str) -> Option<Payment> {
        self.lock()
            .payments
            .iter()
            .find(|p| p.payment_hash == payment_hash)
            .cloned()
    }

    /// Adds `payment`, or replaces the one with its payment hash.
    pub fn upsert(&self, payment: Payment) {
        self.change(|c| {
            match c
                .payments
                .iter_mut()
                .find(|p| p.payment_hash == payment.payment_hash)
            {
                Some(existing) => *existing = payment,
                None => c.payments.push(payment),
            }
        });
        self.payments_changed.send_replace(());
    }

    /// Edits the payment with `payment_hash`, if there is one.
    pub fn update(&self, payment_hash: &str, edit: impl FnOnce(&mut Payment)) {
        self.change(|c| {
            if let Some(payment) = c
                .payments
                .iter_mut()
                .find(|p| p.payment_hash == payment_hash)
            {
                edit(payment);
            }
        });
        self.payments_changed.send_replace(());
    }

    /// The order flows, most recently opened first.
    pub fn orders(&self) -> Vec<Order> {
        let mut orders = self.lock().orders.clone();
        orders.sort_by_key(|o| std::cmp::Reverse(o.last_opened));
        orders
    }

    pub fn order(&self, session: &str) -> Option<Order> {
        self.lock()
            .orders
            .iter()
            .find(|o| o.session == session)
            .cloned()
    }

    /// Keeps `order`, and prunes the flows (see [`Store::prune_orders`]).
    pub fn remember_order(&self, order: Order) {
        self.prune_orders(|c| {
            c.orders.retain(|o| o.session != order.session);
            c.orders.push(order);
        });
    }

    /// Notes which order flows the latest [`KEPT_TRANSACTIONS`] transactions were paid in, and
    /// drops the others but the [`MAX_ORDERS`] last opened.
    pub fn keep_orders_of(&self, sessions: HashSet<String>) {
        {
            let mut recent = self.recent.lock().unwrap_or_else(|e| e.into_inner());
            if recent.as_ref() == Some(&sessions) {
                return;
            }
            *recent = Some(sessions);
        }
        self.prune_orders(|_| {});
    }

    /// Edits the orders, then keeps those the latest transactions were paid in, and of the
    /// others the [`MAX_ORDERS`] last opened. The last screens of the flows dropped go too.
    fn prune_orders(&self, edit: impl FnOnce(&mut Contents)) {
        let recent = self
            .recent
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let mut dropped = Vec::new();
        self.change(|c| {
            edit(c);
            c.orders.sort_by_key(|o| std::cmp::Reverse(o.last_opened));
            let mut others = 0;
            let payments = &c.payments;
            c.orders.retain(|o| {
                let kept = match &recent {
                    Some(recent) => recent.contains(&o.session),
                    None => payments
                        .iter()
                        .any(|p| p.cop_session.as_deref() == Some(&o.session)),
                };
                others += usize::from(!kept);
                let keep = kept || others <= MAX_ORDERS;
                if !keep {
                    dropped.push(o.session.clone());
                }
                keep
            });
        });
        for session in dropped {
            if let Err(e) = storage::remove(&self.snapshot_file(&session)) {
                log::warn!("could not remove the last screen of an order: {e}");
            }
        }
    }

    /// The URIs to start flows from, in the order the user put them in.
    pub fn known_uris(&self) -> Vec<KnownUri> {
        self.lock()
            .uris
            .iter()
            .filter(|u| !u.hidden)
            .cloned()
            .collect()
    }

    /// What the URI `uri` said of itself, hidden or not.
    pub fn known_uri(&self, uri: &str) -> Option<KnownUri> {
        self.lock().uris.iter().find(|u| u.uri == uri).cloned()
    }

    /// Notes that a flow was started from `uri`. What the server said of itself is kept from the
    /// first time, filling in whatever it had not said yet; a new URI goes on top.
    pub fn learn_uri(&self, uri: KnownUri) {
        self.change(|c| learn(&mut c.uris, uri));
    }

    pub fn forget_uri(&self, uri: &str) {
        if self.lock().uris.iter().any(|u| u.uri == uri) {
            self.change(|c| c.uris.retain(|u| u.uri != uri));
        }
    }

    /// Names `uri` as the user wants it, or as the server does again with `None`.
    pub fn rename_uri(&self, uri: &str, label: Option<String>) {
        self.change(|c| {
            if let Some(known) = c.uris.iter_mut().find(|u| u.uri == uri) {
                known.label = label;
            }
        });
    }

    pub fn hide_uri(&self, uri: &str) {
        self.change(|c| {
            if let Some(known) = c.uris.iter_mut().find(|u| u.uri == uri) {
                known.hidden = true;
            }
        });
    }

    /// Puts `uri` where `before` is among the shown ones, or last with `None`.
    pub fn move_uri(&self, uri: &str, before: Option<&str>) {
        self.change(|c| move_before(&mut c.uris, uri, before));
    }

    /// The file of a flow's snapshot: named by a hash of its session, which comes from the
    /// server's URI and is no file name.
    fn snapshot_file(&self, session: &str) -> String {
        let hash = sha256::Hash::hash(session.as_bytes()).to_string();
        format!("{}/{}.json", self.snapshots, &hash[..32])
    }

    pub fn snapshot(&self, session: &str) -> Option<Snapshot> {
        let text = storage::read(&self.snapshot_file(session))?;
        serde_json::from_str(&text)
            .inspect_err(|e| log::warn!("could not read the last screen of an order: {e}"))
            .ok()
    }

    pub fn save_snapshot(&self, session: &str, snapshot: &Snapshot) {
        let result = serde_json::to_string(snapshot)
            .map_err(|e| e.to_string())
            .and_then(|text| {
                storage::write_private(&self.snapshot_file(session), &text)
                    .map_err(|e| e.to_string())
            });
        if let Err(e) = result {
            log::warn!("could not save the last screen of an order: {e}");
        }
    }
}

/// Fills what a remembered URI lacks with what its most recent flows said of it.
fn backfill(contents: &mut Contents) {
    fn newest<'a>(
        orders: &'a [Order],
        uri: &str,
        field: impl Fn(&'a Order) -> Option<&'a String>,
    ) -> Option<String> {
        orders
            .iter()
            .filter(|o| o.uri == uri && field(o).is_some())
            .max_by_key(|o| o.last_opened)
            .and_then(|o| field(o))
            .cloned()
    }

    for known in &mut contents.uris {
        known.name = known
            .name
            .take()
            .or_else(|| newest(&contents.orders, &known.uri, |o| o.name.as_ref()));
        known.description = known
            .description
            .take()
            .or_else(|| newest(&contents.orders, &known.uri, |o| o.description.as_ref()));
        known.icon = known
            .icon
            .take()
            .or_else(|| newest(&contents.orders, &known.uri, |o| o.icon.as_ref()));
    }
}

fn learn(uris: &mut Vec<KnownUri>, uri: KnownUri) {
    match uris.iter_mut().find(|u| u.uri == uri.uri) {
        Some(known) => {
            known.last_opened = uri.last_opened;
            known.hidden = false;
            // A server that said nothing of itself the first time, or was seen before its icon
            // was kept, gains what it says now; what it already said stays.
            known.name = known.name.take().or(uri.name);
            known.description = known.description.take().or(uri.description);
            known.icon = known.icon.take().or(uri.icon);
        }
        None => uris.insert(0, uri),
    }
    // Past the limit, the hidden ones go first, then those opened longest ago.
    while uris.len() > MAX_URIS {
        let oldest = uris
            .iter()
            .enumerate()
            .min_by_key(|(_, u)| (!u.hidden, u.last_opened))
            .map(|(i, _)| i);
        if let Some(i) = oldest {
            uris.remove(i);
        }
    }
}

fn move_before(uris: &mut Vec<KnownUri>, uri: &str, before: Option<&str>) {
    if before == Some(uri) {
        return;
    }
    let Some(from) = uris.iter().position(|u| u.uri == uri) else {
        return;
    };
    let moved = uris.remove(from);
    let to = before
        .and_then(|b| uris.iter().position(|u| u.uri == b))
        .unwrap_or(uris.len());
    uris.insert(to, moved);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hop(fee_base_msat: u64, fee_ppm: u64) -> RouteHop {
        RouteHop {
            node: "not a key".into(),
            from: "arkade".into(),
            to: "cashu::mint".into(),
            fee_base_msat,
            fee_ppm,
            name: None,
        }
    }

    #[test]
    fn hops_are_paid_on_what_they_forward() {
        // The last hop forwards 1,000,000 msat for 1,000 + 1,000; the first forwards 1,002,000
        // for 500 + 2,004.
        let route = [hop(500, 2_000), hop(1_000, 1_000)];
        assert_eq!(hop_fees_msat(&route, 1_000_000), vec![2_504, 2_000]);
        assert!(hop_fees_msat(&[], 1_000_000).is_empty());
    }

    #[test]
    fn names_a_router_by_its_key_until_it_names_itself() {
        let mut named = hop(0, 0);
        assert_eq!(named.router_name(), "not a key");
        named.name = Some("Coffee Router".into());
        assert_eq!(named.router_name(), "Coffee Router");
        // The generator's x coordinate, a valid key.
        let g = "79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798";
        let key: XOnlyPubKey = g.parse().unwrap();
        let mut old = RouteHop {
            node: format!("<pk={g}>"),
            ..hop(0, 0)
        };
        assert_eq!(old.router_key(), Some(key));
        old.node = g.into();
        assert_eq!(old.router_key(), Some(key));
        assert_eq!(old.router_name(), routing::autoname(&key));
    }

    fn known(uri: &str, last_opened: u64) -> KnownUri {
        KnownUri {
            uri: uri.into(),
            label: None,
            hidden: false,
            name: None,
            description: None,
            icon: None,
            last_opened,
        }
    }

    fn uris(list: &[KnownUri]) -> Vec<&str> {
        list.iter().map(|u| u.uri.as_str()).collect()
    }

    #[test]
    fn new_uris_go_on_top_and_known_ones_stay_put() {
        let mut list = vec![known("a", 1), known("b", 2)];
        learn(&mut list, known("c", 3));
        assert_eq!(uris(&list), ["c", "a", "b"]);

        list[1].hidden = true;
        learn(&mut list, known("a", 4));
        assert_eq!(uris(&list), ["c", "a", "b"]);
        assert_eq!(list[1].last_opened, 4);
        assert!(!list[1].hidden, "opening it again shows it again");
    }

    #[test]
    fn learn_fills_in_what_the_server_had_not_said() {
        let mut before = known("a", 1);
        before.name = Some("Faucet".into());
        let mut list = vec![before];

        let mut now = known("a", 2);
        now.name = Some("Another name".into());
        now.description = Some("Free test sats".into());
        now.icon = Some("data:image/svg+xml,%3Csvg%2F%3E".into());
        learn(&mut list, now);

        assert_eq!(list[0].name.as_deref(), Some("Faucet"));
        assert_eq!(list[0].description.as_deref(), Some("Free test sats"));
        assert_eq!(
            list[0].icon.as_deref(),
            Some("data:image/svg+xml,%3Csvg%2F%3E")
        );
    }

    #[test]
    fn backfills_uris_from_the_latest_flow_with_metadata() {
        let mut contents = Contents {
            orders: vec![
                Order {
                    session: "old".into(),
                    uri: "cop://a".into(),
                    name: None,
                    description: None,
                    icon: None,
                    last_opened: 1,
                    single_use: false,
                },
                Order {
                    session: "new".into(),
                    uri: "cop://a".into(),
                    name: Some("Faucet".into()),
                    description: Some("Free test sats".into()),
                    icon: Some("data:image/svg+xml,%3Csvg%2F%3E".into()),
                    last_opened: 2,
                    single_use: false,
                },
            ],
            uris: vec![known("cop://a", 2)],
            ..Default::default()
        };

        backfill(&mut contents);

        assert_eq!(contents.uris[0].name.as_deref(), Some("Faucet"));
        assert_eq!(
            contents.uris[0].description.as_deref(),
            Some("Free test sats")
        );
        assert_eq!(
            contents.uris[0].icon.as_deref(),
            Some("data:image/svg+xml,%3Csvg%2F%3E")
        );
    }

    #[test]
    fn hidden_uris_go_first_past_the_limit() {
        let mut list: Vec<_> = (0..MAX_URIS as u64)
            .map(|i| known(&i.to_string(), 100 + i))
            .collect();
        list[30].hidden = true;
        learn(&mut list, known("new", 1000));
        assert_eq!(list.len(), MAX_URIS);
        assert!(!list.iter().any(|u| u.uri == "30"));

        learn(&mut list, known("newer", 1001));
        assert!(
            !list.iter().any(|u| u.uri == "0"),
            "then the one opened longest ago"
        );
    }

    #[test]
    fn moves_before_another_or_last() {
        let mut list = vec![known("a", 1), known("b", 2), known("c", 3)];
        move_before(&mut list, "c", Some("a"));
        assert_eq!(uris(&list), ["c", "a", "b"]);
        move_before(&mut list, "c", None);
        assert_eq!(uris(&list), ["a", "b", "c"]);
        move_before(&mut list, "a", Some("c"));
        assert_eq!(uris(&list), ["b", "a", "c"]);
        move_before(&mut list, "b", Some("b"));
        assert_eq!(uris(&list), ["b", "a", "c"]);
    }
}
