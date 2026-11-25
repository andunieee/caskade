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
}
