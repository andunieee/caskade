//! Paying and being paid with [Cassis](https://github.com/andunieee/cassis).
//!
//! The wallet's Ark server is a Cassis network (`arkade`, `arkade::mutinynet` or
//! `arkade::<host>`), served by the wallet's own Ark client: it locks the HTLCs of payments and
//! claims the ones it is paid (see [`htlc::ArkHtlcs`]), so the wallet's coins are all there is.
//! The Cassis node's identity derives from the same recovery phrase.

mod htlc;
pub mod store;

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, LazyLock, Mutex},
};

use bip39::Mnemonic;
use bitcoin::hashes::{Hash, sha256};
use cassis_core::{Invoice, NetworkId, keys::NodeKeys, sats_for_msat, unix_now};
use cassis_wallet::{Node, NodeConfig, db::TransactionHash};
use serde_json::Value;

use crate::ark::{Backend, HistoryEntry, TxKind, on_runtime};
use htlc::ArkHtlcs;
use store::{Direction, Order, Payment, PaymentStatus, Store};

/// The nostr relays routes are read from, until the user picks their own.
pub const DEFAULT_RELAYS: &[&str] = &[
    "wss://nos.lol",
    "wss://relay.ditto.pub",
    "wss://relay.primal.net",
    "wss://nostr.wine",
];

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

/// The nodes started in this process with their stores, by the recovery phrase they belong to.
/// A node's database can only be open once, so reconnecting to another server keeps the node;
/// so does the store, since earlier connections keep settling their payments.
static NODES: LazyLock<Mutex<HashMap<String, (Node, Arc<Store>)>>> = LazyLock::new(Mutex::default);

async fn node_for(mnemonic: &Mnemonic) -> Result<(Node, Arc<Store>), String> {
    let words = mnemonic.to_string();
    // Not the phrase itself: it names a directory.
    let tag = sha256::Hash::hash(format!("caskade/cassis-node/{words}").as_bytes());
    let tag = lowercase_hex::encode(&tag.as_byte_array()[..8]);
    if let Some(found) = NODES.lock().unwrap_or_else(|e| e.into_inner()).get(&tag) {
        return Ok(found.clone());
    }
    let keys = NodeKeys::from_mnemonic(&words).map_err(|e| format!("Cassis keys: {e}"))?;
    let dir = format!("cassis/{tag}");
    let db = cassis_wallet::open_db(&crate::storage::data_dir().join(&dir))?;
    let node = Node::start(
        NodeConfig {
            keys,
            db,
            span: tracing::info_span!("caskade"),
            serve: true,
        },
        Vec::new(),
    )
    .await?;
    let found = (node, Arc::new(Store::load(format!("{dir}/caskade.json"))));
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
        let (node, store) = node_for(&mnemonic).await?;
        let htlcs = Arc::new(ArkHtlcs::new(
            network.clone(),
            backend.clone(),
            store.clone(),
        ));
        node.set_funder(network.clone(), htlcs.clone());
        node.set_receiver(network.clone(), htlcs);
        log::info!("on Cassis as {} on {network}", node.iroh_peer_id());
        Ok(Cassis(Arc::new(Inner {
            node,
            network,
            store,
        })))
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
}

impl PartialEq for PaymentOffer {
    fn eq(&self, other: &Self) -> bool {
        self.invoice.body.payment_hash == other.invoice.body.payment_hash
    }
}

/// What the history keeps of a payment besides the invoice.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PaymentNotes {
    /// Who it is paid to, as the server called itself.
    pub peer: Option<String>,
    /// Shown in place of the invoice's description.
    pub memo: Option<String>,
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
    pub peer: Option<String>,
    pub error: Option<String>,
    /// This entry is the refund of a failed payment, not the payment.
    pub refund: bool,
}

impl CassisInfo {
    fn of(payment: &Payment, refund: bool) -> Self {
        Self {
            payment_hash: payment.payment_hash.clone(),
            direction: payment.direction,
            status: payment.status,
            amount_sat: payment.amount_sat,
            fee_sat: payment.fee_sat(),
            description: payment.description.clone(),
            peer: payment.peer.clone(),
            error: payment.error.clone(),
            refund,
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

    pub fn network(&self) -> &NetworkId {
        &self.0.network
    }

    pub fn orders(&self) -> Vec<Order> {
        self.0.store.orders()
    }

    pub fn remember_order(&self, order: Order) {
        self.0.store.remember_order(order);
    }

    /// Reads an invoice a server sent and works out how it would be paid.
    pub fn offer(&self, invoice: Value) -> Result<PaymentOffer, String> {
        let invoice: Invoice =
            serde_json::from_value(invoice).map_err(|e| format!("not a Cassis invoice: {e}"))?;
        invoice.verify()?;
        let direct = invoice
            .body
            .networks
            .iter()
            .any(|n| *n.target.network() == self.0.network);
        Ok(PaymentOffer {
            amount_sat: sats_for_msat(invoice.body.amount_msat),
            payee: invoice.receiver.payee().to_string(),
            description: invoice.body.description.clone(),
            expires_at: invoice.body.expires_at,
            direct,
            invoice,
        })
    }

    /// Pays `offer` from the wallet, noting `notes` in the history. Returns the Ark transaction
    /// that locked it.
    pub async fn pay(
        &self,
        offer: &PaymentOffer,
        notes: PaymentNotes,
        relays: Vec<String>,
    ) -> Result<Option<String>, String> {
        let (cassis, offer) = (self.clone(), offer.clone());
        on_runtime(async move {
            let inner = &cassis.0;
            let hash = offer.invoice.body.payment_hash.to_string();
            if inner
                .store
                .payment(&hash)
                .is_some_and(|p| p.status == PaymentStatus::Done)
            {
                return Err("This invoice is already paid.".to_string());
            }
            inner.store.upsert(Payment {
                payment_hash: hash.clone(),
                direction: Direction::Sent,
                amount_sat: offer.amount_sat,
                locked_sat: 0,
                description: notes.memo.or_else(|| offer.description.clone()),
                peer: notes.peer,
                cop_session: notes.cop_session,
                status: PaymentStatus::Pending,
                error: None,
                created_at: unix_now(),
                expires_at: offer.expires_at,
                settled_at: None,
                txid: None,
                refund_txid: None,
            });

            // The HTLC is funded from the wallet's coins, see [`ArkHtlcs`].
            let outcome = inner
                .node
                .pay(&offer.invoice, &inner.network, &relays, &HashSet::new())
                .await
                .and_then(|report| report.outcome.map(|_| ()).map_err(|f| f.message));
            inner.store.update(&hash, |p| match &outcome {
                Ok(()) => {
                    p.status = PaymentStatus::Done;
                    p.settled_at = Some(unix_now());
                }
                Err(error) => {
                    p.status = PaymentStatus::Failed;
                    p.error = Some(error.clone());
                }
            });
            outcome.map(|()| inner.store.payment(&hash).and_then(|p| p.txid))
        })
        .await
    }

    /// Whether the wallet can receive from a server that offers to pay from `networks`.
    pub fn can_receive_from(&self, networks: &[String]) -> bool {
        networks.iter().any(|n| *n == self.0.network.0)
    }

    /// Makes the invoice that answers an `invoicerequest` offering `amount_sat`. Returns it as
    /// the JSON to send back.
    pub async fn invoice_for_offer(
        &self,
        amount_sat: u64,
        memo: Option<String>,
        expires_in: Option<u64>,
        peer: Option<String>,
    ) -> Result<Value, String> {
        let cassis = self.clone();
        on_runtime(async move {
            let inner = &cassis.0;
            let expires_at = unix_now() + expires_in.unwrap_or(15 * 60).clamp(60, 24 * 3600);
            // The node keeps the invoice and its preimage, and claims the payment when it comes.
            let invoice = inner
                .node
                .create_invoice(
                    std::slice::from_ref(&inner.network),
                    amount_sat * 1000,
                    expires_at,
                    memo.clone(),
                    None,
                )
                .await?;
            inner.store.upsert(Payment {
                payment_hash: invoice.body.payment_hash.to_string(),
                direction: Direction::Received,
                amount_sat,
                locked_sat: 0,
                description: memo,
                peer,
                cop_session: None,
                status: PaymentStatus::Pending,
                error: None,
                created_at: unix_now(),
                expires_at,
                settled_at: None,
                txid: None,
                refund_txid: None,
            });
            serde_json::to_value(&invoice).map_err(|e| e.to_string())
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
    }

    fn reconcile(&self) {
        let now = unix_now();
        for payment in self.0.store.payments() {
            if payment.status != PaymentStatus::Pending {
                continue;
            }
            let settled = lowercase_hex::decode(&payment.payment_hash)
                .ok()
                .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
                .and_then(|hash| {
                    self.0
                        .node
                        .db()
                        .transactions()
                        .get(TransactionHash(hash))
                        .ok()
                        .flatten()
                });
            self.0.store.update(&payment.payment_hash, |p| {
                if let Some(tx) = settled {
                    p.status = PaymentStatus::Done;
                    p.settled_at = Some(tx.at);
                } else if p.expires_at + 3600 < now {
                    p.status = PaymentStatus::Failed;
                    p.error = Some("expired".into());
                }
            });
        }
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
            peer: None,
            cop_session: None,
            status,
            error: None,
            created_at: 50,
            expires_at: 1000,
            settled_at: None,
            txid: None,
            refund_txid: None,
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
