//! What the wallet keeps of Cassis besides the node's own database: the payments as the history
//! shows them, and the order flows it opened. Both live in `caskade.json` next to the node's
//! database.

use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::storage;

/// How many order flows are kept to be reopened.
const MAX_ORDERS: usize = 20;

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
}

impl Payment {
    pub fn fee_sat(&self) -> u64 {
        self.locked_sat.saturating_sub(self.amount_sat)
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
    pub last_opened: u64,
    /// The server said its URI starts one flow only (`single_use`): scanning it again reopens
    /// this one.
    #[serde(default)]
    pub single_use: bool,
}

#[derive(Default, Serialize, Deserialize)]
struct Contents {
    #[serde(default)]
    payments: Vec<Payment>,
    #[serde(default)]
    orders: Vec<Order>,
}

pub struct Store {
    /// The file, relative to the data directory.
    file: String,
    contents: Mutex<Contents>,
}

impl Store {
    pub fn load(file: String) -> Self {
        let contents = storage::read(&file)
            .and_then(|text| match serde_json::from_str(&text) {
                Ok(contents) => Some(contents),
                Err(e) => {
                    log::warn!("could not read {file}: {e}");
                    None
                }
            })
            .unwrap_or_default();
        Self {
            file,
            contents: Mutex::new(contents),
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

    pub fn remember_order(&self, order: Order) {
        self.change(|c| {
            c.orders.retain(|o| o.session != order.session);
            c.orders.push(order);
            c.orders.sort_by_key(|o| std::cmp::Reverse(o.last_opened));
            c.orders.truncate(MAX_ORDERS);
        });
    }
}
