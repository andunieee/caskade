//! Paying and being paid with [Cassis](https://github.com/andunieee/cassis).
//!
//! The wallet's Ark server is a Cassis network (`arkade`, `arkade::mutinynet` or
//! `arkade::<host>`), served by the wallet's own Ark client: it locks the HTLCs of payments and
//! claims the ones it is paid (see [`htlc::ArkHtlcs`]), so the wallet's coins are all there is.
//! The Cassis node's identity derives from the same recovery phrase.
//!
//! Payers reach the wallet through its payment portal (see [`portal`]), which hands them invoices
//! the wallet keeps no record of (see [`invoice`]).

mod htlc;
mod invoice;
mod portal;
pub mod store;

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, LazyLock, Mutex},
};

use bip39::Mnemonic;
use bitcoin::hashes::{Hash, sha256};
use cassis_core::routing::HopId;
use cassis_core::{Invoice, InvoiceReceiver, NetworkId, keys::NodeKeys, sats_for_msat, unix_now};
use cassis_wallet::{
    DEFAULT_SETTLE_INTERVAL, Node, NodeConfig,
    db::TransactionHash,
    node::{PayRoute, RouteFinder},
};
use serde_json::Value;

use crate::ark::{Backend, HistoryEntry, TxKind, on_runtime};
use htlc::ArkHtlcs;
use portal::Portal;
pub use portal::{Amount, LinkTerms};
use store::{
    Direction, Extras, KnownUri, Order, Payment, PaymentStatus, RouteHop, Snapshot, Store,
    StoredInvoice,
};

/// A relay as typed, as a `wss://` URL. A bare host gets `wss://`; any scheme but `ws` and `wss`
/// is not a relay.
pub fn normalize_relay(relay: &str) -> Option<String> {
    let relay = relay.trim();
    if relay.contains(char::is_whitespace) {
        return None;
    }
    let (scheme, host) = relay.split_once("://").unwrap_or(("wss", relay));
    let host = host.trim_end_matches('/');
    if host.is_empty() || !matches!(scheme, "wss" | "ws") {
        return None;
    }
    Some(format!("{scheme}://{host}"))
}

/// A relay as shown: `wss://` goes without saying, `ws://` is spelled out.
pub fn display_relay(relay: &str) -> &str {
    relay.strip_prefix("wss://").unwrap_or(relay)
}

/// The Cassis network of the Ark server at `server`: only servers at the root of their host
/// have one.
pub fn network_id(server: &str) -> Result<NetworkId, String> {
    let url = server.trim().trim_end_matches('/');
    let spec = if url == ark_client::ARKADE_MAINNET_URL {
        "arkade".to_string()
    } else if url == ark_client::ARKADE_MUTINYNET_URL {
        "arkade::mutinynet".to_string()
    } else {
        let host = url.split_once("://").map_or(url, |(_, host)| host);
        if host.is_empty() || host.contains(['/', '?', '#']) {
            return Err(format!(
                "{url} is not at the root of its host, so it has no Cassis network"
            ));
        }
        format!("arkade::{host}")
    };
    let id = NetworkId::parse(&spec)?;
    // `arkade::<host>` names `https://<host>` (`http` on loopback), and nothing else.
    if id.param().is_some_and(|p| p != "mutinynet") && id.host_url().ok().as_deref() != Some(url) {
        return Err(format!(
            "{url} is not at the root of its host, so it has no Cassis network"
        ));
    }
    Ok(id)
}

/// What a recovery phrase has on Cassis, kept for as long as the process runs.
#[derive(Clone)]
struct Home {
    node: Node,
    store: Arc<Store>,
    portal: Arc<Portal>,
    /// What the preimages of the portal's invoices are keyed with.
    invoice_secret: [u8; 32],
}

/// The nodes started in this process with their stores and portals, by the recovery phrase they
/// belong to. A node's database can only be open once, so reconnecting to another server keeps
/// the node; so does the store, since earlier connections keep settling their payments, and so
/// does the portal, since the links it gave out name its endpoint.
static NODES: LazyLock<Mutex<HashMap<String, Home>>> = LazyLock::new(Mutex::default);

async fn node_for(mnemonic: &Mnemonic) -> Result<Home, String> {
    let words = mnemonic.to_string();
    // Not the phrase itself: it names a directory.
    let tag = sha256::Hash::hash(format!("caskade/cassis-node/{words}").as_bytes());
    let tag = lowercase_hex::encode(&tag.as_byte_array()[..8]);
    if let Some(found) = NODES.lock().unwrap_or_else(|e| e.into_inner()).get(&tag) {
        return Ok(found.clone());
    }
    let keys = NodeKeys::from_mnemonic(&words).map_err(|e| format!("Cassis keys: {e}"))?;
    let portal = Arc::new(Portal::new());
    let dir = format!("cassis/{tag}");
    let db = cassis_wallet::open_db(&crate::storage::data_dir().join(&dir))?;
    let node = Node::start(
        NodeConfig {
            keys,
            db,
            span: tracing::info_span!("caskade"),
            serve: true,
            settle_interval: DEFAULT_SETTLE_INTERVAL,
        },
        Vec::new(),
    )
    .await?;
    let found = Home {
        node,
        store: Arc::new(Store::load(format!("{dir}/caskade.json"))),
        portal,
        invoice_secret: invoice::invoice_secret(&mnemonic.to_seed("")),
    };
    NODES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(tag, found.clone());
    Ok(found)
}

/// The wallet on Cassis. Cheap to clone, compared by identity.
#[derive(Clone)]
pub struct Cassis(Arc<Inner>);

struct Inner {
    node: Node,
    network: NetworkId,
    store: Arc<Store>,
    portal: Arc<Portal>,
    invoice_secret: [u8; 32],
    /// The wallet's connection to the Ark server, for what the node does not tell of it: the
    /// dust limit an invoice's amount must clear, say.
    backend: Backend,
}

impl PartialEq for Cassis {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// Puts the wallet connected as `backend` to `server` on Cassis.
pub async fn open(backend: Backend, server: String, mnemonic: Mnemonic) -> Result<Cassis, String> {
    on_runtime(async move {
        let network = network_id(&server)?;
        let Home {
            node,
            store,
            portal,
            invoice_secret,
        } = node_for(&mnemonic).await?;
        let htlcs = Arc::new(ArkHtlcs::new(
            network.clone(),
            backend.clone(),
            store.clone(),
        ));
        node.set_funder(network.clone(), htlcs.clone());
        node.set_receiver(network.clone(), htlcs);
        node.set_preimage_releaser(Arc::new(invoice::Releaser {
            network: network.clone(),
            store: store.clone(),
            secret: invoice_secret,
        }));
        log::info!("on Cassis as {} on {network}", node.iroh_peer_id());
        let cassis = Cassis(Arc::new(Inner {
            node,
            network,
            store,
            portal: portal.clone(),
            invoice_secret,
            backend,
        }));
        // Answer the links handed out before, from this wallet.
        portal.serve_for(&cassis);
        tokio::spawn(async move {
            if let Err(error) = portal.endpoint().await {
                log::warn!("the payment portal is closed: {error}");
            }
        });
        Ok(cassis)
    })
    .await
}

/// What paying an invoice would do, for the wallet's payment screen. Everything here comes from
/// the invoice itself, never from the page it was sent with.
#[derive(Clone, Debug)]
pub struct PaymentOffer {
    invoice: Invoice,
    pub amount_sat: u64,
    /// The payee's key.
    pub payee: String,
    pub description: Option<String>,
    pub expires_at: u64,
    /// Whether it is payable on the wallet's own network, without a route.
    pub direct: bool,
    /// Whether it is payable on other networks too, over a route.
    pub routed: bool,
}

impl PaymentOffer {
    pub fn payment_hash(&self) -> String {
        self.invoice.body.payment_hash.to_string()
    }

    /// Everything the invoice says, field by field, as names and values.
    pub fn fields(&self) -> Vec<(String, String)> {
        let body = &self.invoice.body;
        let receiver = &self.invoice.receiver;
        let mut fields = vec![(
            "Kind".to_string(),
            match receiver {
                InvoiceReceiver::Direct(_) => "Direct: signed and paid at the payee",
                InvoiceReceiver::Gateway(_) => "Gateway: co-signed by the payee and their gateway",
                InvoiceReceiver::Delegated(_) => {
                    "Delegated: issued by a gateway under the payee's standing authorization"
                }
            }
            .to_string(),
        )];
        fields.push(("Payee".into(), receiver.payee().to_string()));
        if let Some(gateway) = receiver.gateway() {
            fields.push(("Gateway".into(), gateway.to_string()));
        }
        if let InvoiceReceiver::Delegated(delegated) = receiver {
            fields.push((
                "Preimage server".into(),
                delegated.preimage_server.to_string(),
            ));
        }
        fields.push(("Payment hash".into(), body.payment_hash.to_string()));
        fields.push(("Amount".into(), format!("{} msat", body.amount_msat)));
        fields.push((
            "Expires".into(),
            format!(
                "{} ({})",
                crate::format::format_time(body.expires_at as i64),
                body.expires_at
            ),
        ));
        if let Some(description) = &body.description {
            fields.push(("Description".into(), description.clone()));
        }
        for entry in &body.networks {
            let network = entry.target.network();
            fields.push((
                format!(
                    "Pay on {} (min delta {}s)",
                    crate::format::network_name(&network.0),
                    self.invoice.incoming_delta_for(network)
                ),
                entry.target.target_string(),
            ));
        }
        if let Some(relay) = &body.iroh_relay {
            fields.push(("Relay".into(), relay.clone()));
        }
        if let Some(metadata) = &body.metadata {
            let hex: String = metadata
                .as_bytes()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            fields.push((
                format!("Metadata ({} bytes)", metadata.as_bytes().len()),
                hex,
            ));
        }
        fields
    }

    /// The invoice as it was sent, indented.
    pub fn json(&self) -> String {
        serde_json::to_string_pretty(&self.invoice).unwrap_or_default()
    }
}

impl PartialEq for PaymentOffer {
    fn eq(&self, other: &Self) -> bool {
        self.invoice.body.payment_hash == other.invoice.body.payment_hash
    }
}

/// The ways to pay an invoice, best first, as the payment screen goes through them: the direct
/// one when there is one, then routes over the other networks it accepts, around the hops
/// attempts to pay it failed at. Cheap to clone.
#[derive(Clone)]
pub struct Routes(Arc<tokio::sync::Mutex<RouteFinder>>);

impl PartialEq for Routes {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// A route an invoice can be paid over, as the payment screen lists them.
#[derive(Clone, Debug, PartialEq)]
pub struct RouteOption {
    route: PayRoute,
    /// Its hops: none when the invoice is paid directly.
    pub hops: Vec<RouteHop>,
    /// What it costs on top of the invoice.
    pub fee_msat: u64,
}

/// What the history keeps of a payment besides the invoice.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PaymentNotes {
    /// Who it is paid to, as the server called itself.
    pub peer: Option<String>,
    /// The order flow it is paid in.
    pub cop_session: Option<String>,
}

/// What the history shows of a Cassis payment.
#[derive(Clone, Debug, PartialEq)]
pub struct CassisInfo {
    pub payment_hash: String,
    pub direction: Direction,
    pub status: PaymentStatus,
    pub amount_sat: u64,
    pub fee_sat: u64,
    pub description: Option<String>,
    pub invoice: Option<StoredInvoice>,
    pub peer: Option<String>,
    pub error: Option<String>,
    /// This entry is the refund of a failed payment, not the payment.
    pub refund: bool,
    /// The order flow it was paid in.
    pub cop_session: Option<String>,
    /// The Ark transaction that locked it (sent) or claimed it (received).
    pub txid: Option<String>,
    /// The Ark transaction that took a failed payment back.
    pub refund_txid: Option<String>,
    /// When the HTLC of a sent payment can be taken back.
    pub refund_at: Option<u64>,
    /// Its HTLC is locked, and neither claimed nor taken back.
    pub htlc_pending: bool,
    /// Paying it reported an error after locking its coins, which the payee can still claim.
    pub likely_failed: bool,
    pub expires_at: u64,
    pub route: Vec<RouteHop>,
    pub failed_hop: Option<u32>,
    pub hop_error: Option<String>,
    /// The note the payer left with a received payment.
    pub payer_note: Option<String>,
}

impl CassisInfo {
    /// What each hop of the route charged, in msat.
    pub fn hop_fees_msat(&self) -> Vec<u64> {
        let amount_msat = self
            .invoice
            .as_ref()
            .map_or(self.amount_sat * 1000, |i| i.0.body.amount_msat);
        store::hop_fees_msat(&self.route, amount_msat)
    }

    fn of(payment: &Payment, refund: bool) -> Self {
        Self {
            payment_hash: payment.payment_hash.clone(),
            direction: payment.direction,
            status: payment.status,
            amount_sat: payment.amount_sat,
            fee_sat: payment.fee_sat(),
            description: payment.description.clone(),
            invoice: payment.invoice.clone(),
            peer: payment.peer.clone(),
            error: payment.error.clone(),
            refund,
            cop_session: payment.cop_session.clone(),
            txid: payment.txid.clone(),
            refund_txid: payment.refund_txid.clone(),
            refund_at: payment.refund_at,
            htlc_pending: payment.htlc_pending(),
            likely_failed: payment.likely_failed(),
            expires_at: payment.expires_at,
            route: payment.route.clone(),
            failed_hop: payment.failed_hop,
            hop_error: payment.hop_error.clone(),
            payer_note: payment.extras.note.clone(),
        }
    }
}

/// The history id of a Cassis payment that has no Ark transaction of its own.
pub fn entry_id(payment_hash: &str) -> String {
    format!("cassis:{payment_hash}")
}

impl Cassis {
    /// The wallet's identity on Cassis: the iroh key payers reach it by.
    pub fn node_id(&self) -> String {
        self.0.node.iroh_peer_id()
    }

    /// The endpoint order flows to `server` (an iroh id) go out from: the one the node talks to
    /// it from, with the key it derives for that server. Runs on the Ark runtime.
    pub fn peer_endpoint(&self, server: &str) -> freya_cop::EndpointFuture {
        let node = self.0.node.clone();
        let server = server.to_string();
        Box::pin(async move {
            let peer = server
                .parse::<iroh::PublicKey>()
                .map_err(|e| format!("endpoint id: {e}"))?;
            Ok(node.peer_endpoint(&peer).await?.endpoint().clone())
        })
    }

    pub fn network(&self) -> &NetworkId {
        &self.0.network
    }

    pub fn orders(&self) -> Vec<Order> {
        self.0.store.orders()
    }

    pub fn order(&self, session: &str) -> Option<Order> {
        self.0.store.order(session)
    }

    pub fn remember_order(&self, order: Order) {
        self.0.store.remember_order(order);
    }

    pub fn known_uris(&self) -> Vec<KnownUri> {
        self.0.store.known_uris()
    }

    /// What the COP URI `uri` said of itself, hidden or not.
    pub fn known_uri(&self, uri: &str) -> Option<KnownUri> {
        self.0.store.known_uri(uri)
    }

    pub fn learn_uri(&self, uri: KnownUri) {
        self.0.store.learn_uri(uri);
    }

    pub fn forget_uri(&self, uri: &str) {
        self.0.store.forget_uri(uri);
    }

    pub fn rename_uri(&self, uri: &str, label: Option<String>) {
        self.0.store.rename_uri(uri, label);
    }

    pub fn hide_uri(&self, uri: &str) {
        self.0.store.hide_uri(uri);
    }

    pub fn move_uri(&self, uri: &str, before: Option<&str>) {
        self.0.store.move_uri(uri, before);
    }

    /// The last screen of the order flow `session`, if it showed one.
    pub fn snapshot(&self, session: &str) -> Option<Snapshot> {
        self.0.store.snapshot(session)
    }

    pub fn save_snapshot(&self, session: &str, snapshot: &Snapshot) {
        self.0.store.save_snapshot(session, snapshot);
    }

    /// The history entry of the payment `payment_hash`, as the store has it. The history only
    /// shows it after a refresh.
    pub fn payment_entry(&self, payment_hash: &str) -> Option<HistoryEntry> {
        let payment = self.0.store.payment(payment_hash)?;
        let amount = payment.amount_sat as i64;
        Some(HistoryEntry {
            txid: entry_id(&payment.payment_hash),
            kind: TxKind::Ark,
            amount_sat: match payment.direction {
                Direction::Sent => -amount,
                Direction::Received => amount,
            },
            time: Some(payment.created_at as i64),
            pending: payment.status == PaymentStatus::Pending,
            cassis: Some(CassisInfo::of(&payment, false)),
        })
    }

    /// The latest invoice the wallet sent in the order flow `cop_session` that is neither paid nor
    /// expired yet.
    pub fn awaited_in(&self, cop_session: &str) -> Option<Payment> {
        let now = unix_now();
        self.0
            .store
            .payments()
            .into_iter()
            .filter(|p| {
                p.direction == Direction::Received
                    && p.status == PaymentStatus::Pending
                    && p.settled_at.is_none()
                    && p.expires_at > now
                    && p.cop_session.as_deref() == Some(cop_session)
            })
            .max_by_key(|p| p.created_at)
    }

    /// The sent payments whose HTLCs are locked, and neither claimed nor taken back yet.
    pub fn pending_htlcs(&self) -> Vec<Payment> {
        let mut pending: Vec<_> = self
            .0
            .store
            .payments()
            .into_iter()
            .filter(Payment::htlc_pending)
            .collect();
        pending.sort_by_key(|p| std::cmp::Reverse(p.created_at));
        pending
    }

    /// A link to the wallet's payment portal for payers to scan, asking for `terms`.
    pub async fn receive_link(&self, terms: LinkTerms) -> Result<String, String> {
        let portal = self.0.portal.clone();
        on_runtime(async move { portal.receive_link(terms).await }).await
    }

    /// Whether the node has claimed the payment for `payment_hash`. The claim is in the store a
    /// moment before the node records it.
    pub fn is_settled(&self, payment_hash: &str) -> bool {
        self.0
            .store
            .payment(payment_hash)
            .is_some_and(|p| p.settled_at.is_some())
            || self.settled_at(payment_hash).is_some()
    }

    /// Changes each time a payment is added or edited, as when the node claims one.
    pub fn watch_payments(&self) -> tokio::sync::watch::Receiver<()> {
        self.0.store.watch_payments()
    }

    /// When the node claimed the payment for `payment_hash`, or the payee claimed it from us.
    fn settled_at(&self, payment_hash: &str) -> Option<u64> {
        let hash = lowercase_hex::decode(payment_hash)
            .ok()
            .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())?;
        let tx = self
            .0
            .node
            .db()
            .transactions()
            .get(TransactionHash(hash))
            .ok()
            .flatten()?;
        Some(tx.at)
    }

    /// The smallest amount an invoice can ask for: below the operator's dust limit no wallet could
    /// lock an HTLC for it, so the invoice could never be paid.
    async fn minimum_invoice_sat(&self) -> Result<u64, String> {
        let backend = self.0.backend.clone();
        on_runtime(async move {
            backend
                .client()
                .server_info()
                .await
                .map(|info| info.dust.to_sat())
                .map_err(|e| format!("could not read the server's dust limit: {e}"))
        })
        .await
    }

    /// An invoice for `amount_sat` the wallet keeps no record of: its metadata brings its terms
    /// back with the payment, see [`invoice`].
    async fn issue_invoice(
        &self,
        amount_sat: u64,
        memo: Option<String>,
        expires_in: Option<u64>,
        peer: Option<String>,
        note: Option<String>,
    ) -> Result<Invoice, String> {
        let minimum = self.minimum_invoice_sat().await?;
        if amount_sat < minimum.max(1) {
            return Err(format!(
                "The smallest invoice is {minimum} sats, the server's dust limit."
            ));
        }
        let inner = &self.0;
        let expires_at = unix_now() + expires_in.unwrap_or(15 * 60).clamp(60, 24 * 3600);
        let (metadata, preimage) = invoice::issue(
            &inner.invoice_secret,
            invoice::Terms {
                amount_msat: amount_sat * 1000,
                expires_at,
                memo: memo.clone(),
                peer,
                note,
            },
        )?;
        inner
            .node
            .build_invoice(
                std::slice::from_ref(&inner.network),
                preimage.sha256(),
                amount_sat * 1000,
                expires_at,
                memo,
                Some(metadata),
            )
            .await
    }

    /// Reads an invoice a server sent and works out how it would be paid.
    pub fn offer(&self, invoice: Value) -> Result<PaymentOffer, String> {
        let invoice: Invoice =
            serde_json::from_value(invoice).map_err(|e| format!("not a Cassis invoice: {e}"))?;
        invoice.verify()?;
        let networks = || invoice.body.networks.iter().map(|n| n.target.network());
        let direct = networks().any(|n| *n == self.0.network);
        let routed = networks().any(|n| *n != self.0.network);
        Ok(PaymentOffer {
            amount_sat: sats_for_msat(invoice.body.amount_msat),
            payee: invoice.receiver.payee().to_string(),
            description: invoice.body.description.clone(),
            expires_at: invoice.body.expires_at,
            direct,
            routed,
            invoice,
        })
    }

    /// The ways to pay `offer`, over the routers announced on `relays`.
    pub fn routes(&self, offer: &PaymentOffer, relays: Vec<String>) -> Routes {
        let mut finder = RouteFinder::new(offer.invoice.clone(), self.0.network.clone(), relays);
        let failed_hops = self
            .0
            .store
            .payment(&offer.payment_hash())
            .map(|p| p.failed_hops)
            .unwrap_or_default();
        hop_ids(&failed_hops)
            .into_iter()
            .for_each(|hop| finder.skip_hop(hop));
        Routes(Arc::new(tokio::sync::Mutex::new(finder)))
    }

    /// `options` but the ones over a hop an attempt to pay `offer` failed at.
    pub fn around_failed_hops(
        &self,
        offer: &PaymentOffer,
        mut options: Vec<RouteOption>,
    ) -> Vec<RouteOption> {
        let failed = self
            .0
            .store
            .payment(&offer.payment_hash())
            .map(|p| hop_ids(&p.failed_hops))
            .unwrap_or_default();
        options.retain(|option| {
            !option
                .route
                .hops
                .iter()
                .any(|hop| failed.contains(&hop.id()))
        });
        options
    }

    /// Up to `n` more of `routes`, to pay `offer` over. `Err` when there is none, saying why.
    pub async fn more_routes(
        &self,
        routes: &Routes,
        offer: &PaymentOffer,
        n: usize,
    ) -> Result<Vec<RouteOption>, String> {
        let (cassis, routes, offer) = (self.clone(), routes.clone(), offer.clone());
        on_runtime(async move {
            // The names routers published, as earlier payments learned them.
            let names: HashMap<String, String> = cassis
                .0
                .store
                .payments()
                .into_iter()
                .flat_map(|p| p.route)
                .filter_map(|hop| Some((hop.router_key()?.to_hex(), hop.name?)))
                .collect();
            let mut finder = routes.0.lock().await;
            let mut found = Vec::new();
            while found.len() < n {
                match finder.next().await {
                    Ok(route) => found.push(RouteOption {
                        hops: route
                            .hops
                            .iter()
                            .map(|hop| RouteHop {
                                name: names.get(&hop.node_pubkey.to_hex()).cloned(),
                                ..route_hop(hop)
                            })
                            .collect(),
                        fee_msat: route
                            .cost_msat()
                            .saturating_sub(offer.invoice.body.amount_msat),
                        route,
                    }),
                    Err(error) if found.is_empty() => return Err(error),
                    Err(_) => break,
                }
            }
            Ok(found)
        })
        .await
    }

    /// Pays `offer` from the wallet over `route`, or the next of `routes`, noting `notes` in the
    /// history. Returns the Ark transaction that locked it.
    pub async fn pay(
        &self,
        offer: &PaymentOffer,
        notes: PaymentNotes,
        routes: &Routes,
        route: Option<RouteOption>,
    ) -> Result<Option<String>, String> {
        let (cassis, offer, routes) = (self.clone(), offer.clone(), routes.clone());
        on_runtime(async move {
            let inner = &cassis.0;
            let hash = offer.invoice.body.payment_hash.to_string();
            let earlier = inner.store.payment(&hash);
            if let Some(earlier) = &earlier {
                if earlier.status == PaymentStatus::Done {
                    return Err("This invoice is already paid.".to_string());
                }
                // Its history is in the record this one would replace.
                if earlier.txid.is_some() {
                    return Err(
                        "Coins were already locked to pay this invoice, so it cannot be paid again."
                            .to_string(),
                    );
                }
            }
            let failed_hops = earlier.map(|p| p.failed_hops).unwrap_or_default();
            let skip_hops = hop_ids(&failed_hops);
            inner.store.upsert(Payment {
                payment_hash: hash.clone(),
                direction: Direction::Sent,
                amount_sat: offer.amount_sat,
                locked_sat: 0,
                description: offer.description.clone(),
                invoice: Some(StoredInvoice(offer.invoice.clone())),
                peer: notes.peer,
                cop_session: notes.cop_session,
                status: PaymentStatus::Pending,
                error: None,
                created_at: unix_now(),
                expires_at: offer.expires_at,
                settled_at: None,
                txid: None,
                refund_txid: None,
                refund_at: None,
                route: Vec::new(),
                failed_hop: None,
                hop_error: None,
                failed_hops,
                extras: Extras::default(),
            });

            // The route picked on the payment screen, unless it crosses a hop an earlier attempt
            // failed at, or else the next one, which goes around those hops.
            let route = match route.filter(|option| {
                !option
                    .route
                    .hops
                    .iter()
                    .any(|hop| skip_hops.contains(&hop.id()))
            }) {
                Some(option) => Ok(option.route),
                None => routes.0.lock().await.next().await,
            };
            // The HTLC is funded from the wallet's coins, see [`ArkHtlcs`].
            let outcome = match route {
                Ok(route) => {
                    inner
                        .node
                        .pay_with_route(&offer.invoice, &inner.network, &route)
                        .await
                }
                Err(error) => Err(error),
            };
            // A payment that could not start has no route; otherwise the report says how far it
            // got.
            let mut failed_hop = None;
            let outcome = outcome.and_then(|report| {
                let route: Vec<RouteHop> = report.route.iter().map(route_hop).collect();
                inner.store.update(&hash, |p| p.route = route.clone());
                name_routers(inner.store.clone(), hash.clone(), report.route.clone());
                report.outcome.map(|_| ()).map_err(|failure| {
                    if let Some(hop) = &failure.hop {
                        failed_hop = report.route.get(hop.index).map(|hop| hop.id());
                        inner.store.update(&hash, |p| {
                            p.failed_hop = u32::try_from(hop.index).ok();
                            p.hop_error = Some(hop.error.to_string());
                            p.failed_hops.extend(route.get(hop.index).cloned());
                        });
                    }
                    failure.message
                })
            });
            if let Some(hop) = failed_hop {
                routes.0.lock().await.skip_hop(hop);
            }
            inner.store.update(&hash, |p| match &outcome {
                Ok(()) => {
                    p.status = PaymentStatus::Done;
                    p.settled_at = Some(unix_now());
                }
                Err(error) => {
                    // Once coins are locked the payee can still claim them whatever the report
                    // says, so the payment stays pending until it is claimed or taken back.
                    if p.txid.is_none() {
                        p.status = PaymentStatus::Failed;
                    }
                    p.error = Some(error.clone());
                }
            });
            outcome.map(|()| inner.store.payment(&hash).and_then(|p| p.txid))
        })
        .await
    }

    /// Makes the invoice that answers an `invoicerequest` offering `amount_sat` in the order
    /// flow `cop_session`. Returns it as the JSON to send back, and its payment hash.
    pub async fn invoice_for_offer(
        &self,
        amount_sat: u64,
        description: Option<String>,
        peer: Option<String>,
        cop_session: Option<String>,
    ) -> Result<(Value, String), String> {
        let cassis = self.clone();
        on_runtime(async move {
            let inner = &cassis.0;
            let minimum = cassis.minimum_invoice_sat().await?;
            if amount_sat < minimum.max(1) {
                return Err(format!(
                    "The smallest invoice is {minimum} sats, the server's dust limit."
                ));
            }
            let expires_at = unix_now() + 15 * 60;
            // The node keeps the invoice and its preimage, and claims the payment when it comes.
            let invoice = inner
                .node
                .create_invoice(
                    std::slice::from_ref(&inner.network),
                    amount_sat * 1000,
                    expires_at,
                    description.clone(),
                    None,
                )
                .await?;
            let payment_hash = invoice.body.payment_hash.to_string();
            inner.store.upsert(Payment {
                payment_hash: payment_hash.clone(),
                direction: Direction::Received,
                amount_sat,
                locked_sat: 0,
                description,
                invoice: Some(StoredInvoice(invoice.clone())),
                peer,
                cop_session,
                status: PaymentStatus::Pending,
                error: None,
                created_at: unix_now(),
                expires_at,
                settled_at: None,
                txid: None,
                refund_txid: None,
                refund_at: None,
                route: Vec::new(),
                failed_hop: None,
                hop_error: None,
                failed_hops: Vec::new(),
                extras: Extras::default(),
            });
            let invoice = serde_json::to_value(&invoice).map_err(|e| e.to_string())?;
            Ok((invoice, payment_hash))
        })
        .await
    }

    /// Settles the records of pending payments with what the node knows of them, and adds the
    /// payments to `history`: on the Ark transactions they made, or as entries of their own.
    pub async fn annotate(&self, history: &mut Vec<HistoryEntry>) {
        let cassis = self.clone();
        let payments = on_runtime(async move {
            cassis.reconcile();
            cassis.0.store.payments()
        })
        .await;
        annotate(history, &payments);
        let sessions = history
            .iter()
            .take(store::KEPT_TRANSACTIONS)
            .filter_map(|e| e.cassis.as_ref()?.cop_session.clone())
            .collect();
        let cassis = self.clone();
        on_runtime(async move { cassis.0.store.keep_orders_of(sessions) }).await;
    }

    fn reconcile(&self) {
        let now = unix_now();
        for payment in self.0.store.payments() {
            if payment.status == PaymentStatus::Done {
                continue;
            }
            // A payment marked failed may still have been claimed: the node has the last word.
            let settled = self.settled_at(&payment.payment_hash);
            if settled.is_none() && payment.status != PaymentStatus::Pending {
                continue;
            }
            self.0.store.update(&payment.payment_hash, |p| {
                if let Some(at) = settled {
                    p.status = PaymentStatus::Done;
                    p.settled_at = Some(at);
                    p.error = None;
                } else if p.direction == Direction::Sent && p.txid.is_some() {
                    // Locked coins can be claimed until they are taken back, invoice expired or
                    // not.
                    if p.refund_txid.is_some() {
                        p.status = PaymentStatus::Failed;
                    }
                } else if p.expires_at + 3600 < now {
                    p.status = PaymentStatus::Failed;
                    p.error = Some("expired".into());
                }
            });
        }
    }
}

/// Notes the names the routers of a payment published, which can take a while to fetch, so the
/// payment does not wait for them.
fn name_routers(
    store: Arc<Store>,
    payment_hash: String,
    route: Vec<cassis_core::routing::RouteAnnouncement>,
) {
    if route.is_empty() {
        return;
    }
    tokio::spawn(async move {
        let names = futures::future::join_all(route.iter().map(|hop| hop.name())).await;
        if names.iter().all(Option::is_none) {
            return;
        }
        store.update(&payment_hash, |p| {
            for (hop, name) in p.route.iter_mut().zip(names) {
                hop.name = name;
            }
        });
    });
}

/// The announced hops `hops` were made from, to route around.
fn hop_ids(hops: &[RouteHop]) -> HashSet<HopId> {
    hops.iter()
        .filter_map(|hop| {
            Some(HopId {
                node_pubkey: hop.router_key()?,
                from: NetworkId(hop.from.clone()),
                to: NetworkId(hop.to.clone()),
            })
        })
        .collect()
}

fn route_hop(hop: &cassis_core::routing::RouteAnnouncement) -> RouteHop {
    RouteHop {
        node: hop.node_pubkey.to_hex(),
        from: hop.from.0.clone(),
        to: hop.to.0.clone(),
        fee_base_msat: hop.fee_base_msat,
        fee_ppm: hop.fee_ppm,
        name: None,
    }
}

fn annotate(history: &mut Vec<HistoryEntry>, payments: &[Payment]) {
    for payment in payments {
        let mut shown = false;
        for (txid, refund) in [(&payment.txid, false), (&payment.refund_txid, true)] {
            let Some(txid) = txid else { continue };
            if let Some(entry) = history.iter_mut().find(|e| &e.txid == txid) {
                entry.cassis = Some(CassisInfo::of(payment, refund));
                shown |= !refund;
            }
        }
        if shown {
            continue;
        }
        let amount = payment.amount_sat as i64;
        history.push(HistoryEntry {
            txid: entry_id(&payment.payment_hash),
            kind: TxKind::Ark,
            amount_sat: match payment.direction {
                Direction::Sent => -amount,
                Direction::Received => amount,
            },
            time: Some(payment.created_at as i64),
            pending: payment.status == PaymentStatus::Pending,
            cassis: Some(CassisInfo::of(payment, false)),
        });
    }
    // Newest first, unconfirmed onchain transactions on top.
    history.sort_by_key(|e| std::cmp::Reverse(e.time.unwrap_or(i64::MAX)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_relays() {
        assert_eq!(normalize_relay("nos.lol").as_deref(), Some("wss://nos.lol"));
        assert_eq!(
            normalize_relay("  wss://relay.primal.net/ ").as_deref(),
            Some("wss://relay.primal.net")
        );
        assert_eq!(
            normalize_relay("ws://localhost:7777").as_deref(),
            Some("ws://localhost:7777")
        );
        assert_eq!(normalize_relay("https://relay.example.com"), None);
        assert_eq!(normalize_relay("wss://"), None);
        assert_eq!(display_relay("wss://nos.lol"), "nos.lol");
        assert_eq!(display_relay("ws://localhost:7777"), "ws://localhost:7777");
        assert_eq!(normalize_relay(""), None);
        assert_eq!(normalize_relay("nos .lol"), None);
    }

    #[test]
    fn names_the_networks_of_servers() {
        let id = |s: &str| network_id(s).map(|n| n.0);
        assert_eq!(id("https://arkade.computer/").as_deref(), Ok("arkade"));
        assert_eq!(
            id("https://mutinynet.arkade.sh").as_deref(),
            Ok("arkade::mutinynet")
        );
        assert_eq!(
            id("https://ark.example.com").as_deref(),
            Ok("arkade::ark.example.com")
        );
        assert_eq!(
            id("http://localhost:7070").as_deref(),
            Ok("arkade::localhost:7070")
        );
        // The network names a host, and the host an https URL.
        assert!(id("http://ark.example.com").is_err());
        assert!(id("https://ark.example.com/v1").is_err());
    }

    fn payment(hash: &str, direction: Direction, status: PaymentStatus) -> Payment {
        Payment {
            payment_hash: hash.into(),
            direction,
            amount_sat: 100,
            locked_sat: 102,
            description: None,
            invoice: None,
            peer: None,
            cop_session: None,
            status,
            error: None,
            created_at: 50,
            expires_at: 1000,
            settled_at: None,
            txid: None,
            refund_txid: None,
            refund_at: None,
            route: Vec::new(),
            failed_hop: None,
            hop_error: None,
            failed_hops: Vec::new(),
            extras: Extras::default(),
        }
    }

    fn ark(txid: &str, amount_sat: i64, time: i64) -> HistoryEntry {
        HistoryEntry {
            txid: txid.into(),
            kind: TxKind::Ark,
            amount_sat,
            time: Some(time),
            pending: false,
            cassis: None,
        }
    }

    #[test]
    fn payments_go_on_their_transactions_or_on_their_own() {
        let mut history = vec![
            ark("lock", -102, 60),
            ark("refund", 102, 90),
            ark("other", 5, 10),
        ];
        let paid = Payment {
            txid: Some("lock".into()),
            ..payment("aa", Direction::Sent, PaymentStatus::Failed)
        };
        let refunded = Payment {
            refund_txid: Some("refund".into()),
            ..paid.clone()
        };
        let waiting = payment("bb", Direction::Received, PaymentStatus::Pending);
        annotate(&mut history, &[refunded, waiting]);

        let ids: Vec<_> = history.iter().map(|e| e.txid.as_str()).collect();
        assert_eq!(ids, ["refund", "lock", "cassis:bb", "other"]);
        assert_eq!(history[0].cassis.as_ref().map(|c| c.refund), Some(true));
        assert_eq!(history[1].cassis.as_ref().map(|c| c.fee_sat), Some(2));
        assert!(history[2].pending);
        assert_eq!(history[2].amount_sat, 100);
        assert_eq!(history[3].cassis, None);
    }
}
