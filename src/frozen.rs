//! The last screen of an order flow, kept so it can be shown when the server no longer has the
//! flow: taken from the live page, and drawn again by a host that never talks to anyone.

use std::{cell::RefCell, collections::BTreeMap, rc::Rc};

use freya::prelude::*;
use freya_hypereffect::{HyperHost, HyperView, SharedHost, SharedSkin};
use hypereffect::{Component as HeComponent, Map, Value, client::ResolvedTree};

use crate::cassis::store::Snapshot;

/// What `host` shows now, `None` while it shows nothing (before the server's first element).
pub fn take(host: &dyn HyperHost) -> Option<Snapshot> {
    let tree = host.tree();
    if tree.is_empty() {
        return None;
    }
    let mut values = BTreeMap::new();
    for path in binds(&tree) {
        if let Some(value) = host.value(&path) {
            values.insert(path, value);
        }
    }
    Some(Snapshot {
        tree: hypereffect::serde_json::to_value(&tree).ok()?,
        values,
        taken_at: jiff::Timestamp::now().as_second() as u64,
    })
}

/// The signals the controls of `tree` show.
fn binds(tree: &[ResolvedTree]) -> Vec<String> {
    let mut paths = Vec::new();
    for node in tree {
        if let Some(path) = node.attrs.get("bind").and_then(Value::as_str)
            && !path.is_empty()
        {
            paths.push(path.to_string());
        }
        paths.extend(binds(&node.children));
    }
    paths
}

/// A tree as [`take`] serialized it.
fn tree_of(value: &Value) -> Option<ResolvedTree> {
    let node = value.as_object()?;
    Some(ResolvedTree {
        id: node.get("id")?.as_str()?.to_string(),
        component: hypereffect::serde_json::from_value::<HeComponent>(node.get("type")?.clone())
            .ok()?,
        attrs: node
            .get("attrs")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_else(Map::new),
        children: node
            .get("children")
            .and_then(Value::as_array)
            .map(|children| children.iter().filter_map(tree_of).collect())
            .unwrap_or_default(),
    })
}

/// A page that is over: it shows what it showed last, and nothing on it does anything.
struct Frozen {
    tree: Vec<ResolvedTree>,
    values: BTreeMap<String, Value>,
}

impl HyperHost for Frozen {
    fn tree(&self) -> Vec<ResolvedTree> {
        self.tree.clone()
    }

    fn value(&self, path: &str) -> Option<Value> {
        self.values.get(path).cloned()
    }

    fn write(&mut self, _: &str, _: Value) {}

    fn act(&mut self, _: &str, _: &str) {}

    fn is_closed(&self) -> bool {
        true
    }
}

/// Draws a [`Snapshot`].
pub struct FrozenPage {
    pub snapshot: Snapshot,
    pub skin: SharedSkin,
}

impl PartialEq for FrozenPage {
    fn eq(&self, other: &Self) -> bool {
        self.snapshot == other.snapshot && Rc::ptr_eq(&self.skin, &other.skin)
    }
}

impl Component for FrozenPage {
    fn render(&self) -> impl IntoElement {
        let rev = use_state(|| 0u64);
        let snapshot = self.snapshot.clone();
        let host: SharedHost = use_hook(move || {
            let tree = match &snapshot.tree {
                Value::Array(roots) => roots.iter().filter_map(tree_of).collect(),
                _ => Vec::new(),
            };
            Rc::new(RefCell::new(Frozen {
                tree,
                values: snapshot.values,
            }))
        });
        HyperView::new(host, rev).skin(self.skin.clone())
    }
}

#[cfg(test)]
mod tests {
    use hypereffect::client::Client;

    use super::*;

    struct Live(Client);

    impl HyperHost for Live {
        fn tree(&self) -> Vec<ResolvedTree> {
            self.0.tree()
        }
        fn value(&self, path: &str) -> Option<Value> {
            self.0.value(path).cloned()
        }
        fn write(&mut self, _: &str, _: Value) {}
        fn act(&mut self, _: &str, _: &str) {}
    }

    #[test]
    fn a_snapshot_draws_the_same_tree() {
        let mut client = Client::new();
        client.receive(
            b"signal {\"pay\":{\"amount\":21}}\n\
              element {\"id\":\"root\",\"type\":\"column\"}\n\
              element {\"id\":\"t\",\"type\":\"text\",\"parent\":\"root\",\"text\":\"Two coffees\"}\n\
              element {\"id\":\"a\",\"type\":\"input\",\"parent\":\"root\",\"bind\":\"pay.amount\"}\n",
        );
        let live = Live(client);
        assert!(!live.tree().is_empty());

        let snapshot = take(&live).unwrap();
        assert_eq!(
            snapshot.values,
            BTreeMap::from([("pay.amount".to_string(), Value::from(21))])
        );
        // What is saved reads back as the same tree.
        let text = hypereffect::serde_json::to_string(&snapshot).unwrap();
        let back: Snapshot = hypereffect::serde_json::from_str(&text).unwrap();
        let Value::Array(roots) = &back.tree else {
            panic!("not a list of roots");
        };
        let tree: Vec<_> = roots.iter().filter_map(tree_of).collect();
        assert_eq!(tree, live.tree());
    }

    #[test]
    fn nothing_to_take_before_the_first_element() {
        assert!(take(&Live(Client::new())).is_none());
    }

    /// A page with the rows COP pages are made of: a button next to text, a field, a badge,
    /// other buttons, a column, a checkbox, a progress bar, another row, a notice, a divider.
    #[test]
    fn rows_fit_the_page() {
        let mut lines = String::new();
        let mut el = |json: &str| lines.push_str(&format!("element {json}\n"));
        el(r#"{"id":"root","type":"column"}"#);
        el(r#"{"id":"r1","type":"row","parent":"root"}"#);
        el(r#"{"id":"r1t","type":"text","parent":"r1","text":"Pick a table for tonight"}"#);
        el(r#"{"id":"r1b","type":"button","parent":"r1","label":"Reserve","variant":"primary"}"#);
        el(r#"{"id":"r2","type":"row","parent":"root"}"#);
        el(r#"{"id":"r2i","type":"input","parent":"r2","label":"Email","bind":"email"}"#);
        el(r#"{"id":"r2b","type":"button","parent":"r2","label":"Join"}"#);
        el(r#"{"id":"r3","type":"row","parent":"root"}"#);
        el(r#"{"id":"r3a","type":"badge","parent":"r3","text":"Open"}"#);
        el(r#"{"id":"r3t","type":"text","parent":"r3","text":"Kitchen"}"#);
        el(r#"{"id":"r3b","type":"button","parent":"r3","label":"Order"}"#);
        el(r#"{"id":"r4","type":"row","parent":"root"}"#);
        el(r#"{"id":"r4a","type":"button","parent":"r4","label":"One"}"#);
        el(r#"{"id":"r4b","type":"button","parent":"r4","label":"Two"}"#);
        el(r#"{"id":"r4c","type":"button","parent":"r4","label":"Three","variant":"plain"}"#);
        el(r#"{"id":"r5","type":"row","parent":"root"}"#);
        el(r#"{"id":"r5c","type":"column","parent":"r5"}"#);
        el(r#"{"id":"r5c1","type":"text","parent":"r5c","text":"Margherita"}"#);
        el(r#"{"id":"r5c2","type":"text","parent":"r5c","text":"1200 sats","variant":"caption"}"#);
        el(r#"{"id":"r5b","type":"button","parent":"r5","label":"Add"}"#);
        el(r#"{"id":"r6","type":"row","parent":"root"}"#);
        el(
            r#"{"id":"r6c","type":"checkbox","parent":"r6","label":"Extra cheese","bind":"cheese"}"#,
        );
        el(r#"{"id":"r6b","type":"button","parent":"r6","label":"Save"}"#);
        el(r#"{"id":"r8","type":"row","parent":"root"}"#);
        el(r#"{"id":"r8p","type":"progress","parent":"r8","value":0.4}"#);
        el(r#"{"id":"r8b","type":"button","parent":"r8","label":"Stop"}"#);
        el(r#"{"id":"r9","type":"row","parent":"root"}"#);
        el(r#"{"id":"r9r","type":"row","parent":"r9"}"#);
        el(r#"{"id":"r9r1","type":"button","parent":"r9r","label":"-"}"#);
        el(r#"{"id":"r9r2","type":"text","parent":"r9r","text":"2"}"#);
        el(r#"{"id":"r9r3","type":"button","parent":"r9r","label":"+"}"#);
        el(r#"{"id":"r9b","type":"button","parent":"r9","label":"Remove","variant":"failure"}"#);
        el(r#"{"id":"r10","type":"row","parent":"root"}"#);
        el(r#"{"id":"r10n","type":"notice","parent":"r10","text":"Closing soon"}"#);
        el(r#"{"id":"r10b","type":"button","parent":"r10","label":"OK"}"#);
        el(r#"{"id":"r11","type":"row","parent":"root"}"#);
        el(r#"{"id":"r11d","type":"divider","parent":"r11"}"#);
        el(r#"{"id":"r11b","type":"button","parent":"r11","label":"After"}"#);
        let mut client = Client::new();
        client.receive(lines.as_bytes());
        let snapshot = take(&Live(client)).unwrap();
        const WIDTH: f32 = 380.;
        for (name, skin) in [
            ("caskade", crate::skin::CaskadeSkin::shared()),
            (
                "stock",
                std::rc::Rc::new(freya_hypereffect::StockSkin) as SharedSkin,
            ),
        ] {
            let (snapshot, skin2) = (snapshot.clone(), skin.clone());
            let app = move || {
                rect().width(Size::fill()).padding(16.).child(FrozenPage {
                    snapshot: snapshot.clone(),
                    skin: skin2.clone(),
                })
            };
            let (mut test, _) = freya_testing::TestingRunner::new(
                app,
                freya::prelude::Size2D::new(WIDTH, 900.),
                |_| {},
                1.0,
            );
            test.sync_and_update();
            // Nothing sticks out of its parent on the right: what a row cannot fit would.
            let mut spilled = 0;
            fn check(node: freya_testing::TestingNode, spilled: &mut usize) {
                let right = node.layout().area.max_x();
                for child in node.children() {
                    if child.layout().area.max_x() > right + 0.5 {
                        *spilled += 1;
                    }
                    check(child, spilled);
                }
            }
            if let Some(root) = test.find(|node, _| Some(node)) {
                check(root, &mut spilled);
            }
            assert_eq!(
                spilled, 0,
                "elements stick out of their parent with the {name} skin"
            );
        }
    }
}
