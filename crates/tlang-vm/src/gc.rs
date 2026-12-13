//! Reference cycles. Values are reference counted, so a cycle (a node in
//! its own `kids` list) would never be freed on its own. Only sigs the
//! checker marked `recursive` can be part of one, so only those are
//! tracked, and every so often the tracked ones are checked for cycles
//! nothing else holds, which are then broken.
//!
//! The registry is per thread, not per VM: values can't leave their
//! thread, and after a hot reload the old program's objects are still
//! around, held by the old state, until the host lets go of it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::rc::{Rc, Weak};

use crate::task::TaskObj;
use crate::value::{ListObj, MapObj, SigObj, Value};

/// Collect after this many tracked sigs were made, at the least.
const MIN_THRESHOLD: usize = 1024;

struct Registry {
    tracked: Vec<Weak<SigObj>>,
    /// Tracked sigs made since the last collection.
    since: usize,
    /// Collect once `since` reaches this: the number that survived the last
    /// collection, so the work stays proportional to the allocations.
    threshold: usize,
}

thread_local! {
    static REGISTRY: RefCell<Registry> = const {
        RefCell::new(Registry {
            tracked: Vec::new(),
            since: 0,
            threshold: MIN_THRESHOLD,
        })
    };
}

/// Track a new sig of a recursive type.
pub(crate) fn track(obj: &Rc<SigObj>) {
    REGISTRY.with_borrow_mut(|r| {
        r.tracked.push(Rc::downgrade(obj));
        r.since += 1;
    });
}

/// Whether enough tracked sigs were made since the last collection.
pub(crate) fn due() -> bool {
    REGISTRY.with_borrow(|r| r.since >= r.threshold)
}

/// The number of tracked sigs still alive.
pub fn tracked() -> usize {
    REGISTRY.with_borrow(|r| r.tracked.iter().filter(|w| w.strong_count() > 0).count())
}

/// One object found from the tracked sigs.
enum Node {
    Sig(Rc<SigObj>),
    List(Rc<ListObj>),
    Map(Rc<MapObj>),
    /// A task holds its value once it is done.
    Task(Rc<TaskObj>),
}

impl Node {
    fn of(value: &Value) -> Option<Node> {
        match value {
            Value::Sig(o) => Some(Node::Sig(o.clone())),
            Value::List(o) => Some(Node::List(o.clone())),
            Value::Map(o) => Some(Node::Map(o.clone())),
            Value::Task(o) => Some(Node::Task(o.clone())),
            _ => None,
        }
    }

    fn key(&self) -> *const () {
        match self {
            Node::Sig(o) => Rc::as_ptr(o).cast(),
            Node::List(o) => Rc::as_ptr(o).cast(),
            Node::Map(o) => Rc::as_ptr(o).cast(),
            Node::Task(o) => Rc::as_ptr(o).cast(),
        }
    }

    /// References to it, less the one held here.
    fn refs(&self) -> usize {
        match self {
            Node::Sig(o) => Rc::strong_count(o) - 1,
            Node::List(o) => Rc::strong_count(o) - 1,
            Node::Map(o) => Rc::strong_count(o) - 1,
            Node::Task(o) => Rc::strong_count(o) - 1,
        }
    }

    /// Each object it refers to directly, once per reference.
    fn children(&self, mut f: impl FnMut(&Value)) {
        match self {
            Node::Sig(o) => o.fields.borrow().iter().for_each(f),
            Node::List(o) => o.items.borrow().iter().for_each(f),
            Node::Map(o) => o.entries.borrow().iter().for_each(|(_, v)| f(v)),
            Node::Task(o) => {
                if let Some(value) = o.value() {
                    f(&value);
                }
            }
        }
    }

    /// Empty it, handing over what it held, which breaks the cycles it is
    /// part of.
    fn clear(&self, out: &mut Vec<Value>) {
        match self {
            Node::Sig(o) => out.append(&mut o.fields.borrow_mut()),
            Node::List(o) => out.append(&mut o.items.borrow_mut()),
            Node::Map(o) => {
                let data = std::mem::take(&mut *o.entries.borrow_mut());
                out.extend(data.iter().map(|(_, v)| v.clone()));
            }
            Node::Task(o) => out.extend(o.clear()),
        }
    }
}

/// Free every cycle nothing outside it refers to, and return how many
/// objects that freed. Safe whenever no script code is running.
///
/// The objects reachable from the tracked sigs are counted against each
/// other: whatever has more references than the others account for is held
/// from outside (a local, the host's state, a constant), and so is
/// everything it reaches. The rest is garbage.
pub fn collect() -> usize {
    let roots: Vec<Rc<SigObj>> = REGISTRY.with_borrow_mut(|r| {
        r.tracked.retain(|w| w.strong_count() > 0);
        r.tracked.iter().filter_map(Weak::upgrade).collect()
    });

    let mut nodes: Vec<Node> = Vec::with_capacity(roots.len());
    let mut index: HashMap<*const (), usize> = HashMap::new();
    for obj in roots {
        let node = Node::Sig(obj);
        index.insert(node.key(), nodes.len());
        nodes.push(node);
    }
    let mut i = 0;
    while i < nodes.len() {
        let mut found = Vec::new();
        nodes[i].children(|v| {
            if let Some(child) = Node::of(v) {
                if let Entry::Vacant(slot) = index.entry(child.key()) {
                    slot.insert(nodes.len() + found.len());
                    found.push(child);
                }
            }
        });
        nodes.extend(found);
        i += 1;
    }

    // References from outside: each object's count, less those from
    // other objects found here.
    let mut outside: Vec<isize> = nodes.iter().map(|n| n.refs() as isize).collect();
    for node in &nodes {
        node.children(|v| {
            if let Some(child) = Node::of(v) {
                outside[index[&child.key()]] -= 1;
            }
        });
    }

    let mut live = vec![false; nodes.len()];
    let mut stack: Vec<usize> = (0..nodes.len()).filter(|&i| outside[i] > 0).collect();
    while let Some(i) = stack.pop() {
        if std::mem::replace(&mut live[i], true) {
            continue;
        }
        nodes[i].children(|v| {
            if let Some(child) = Node::of(v) {
                stack.push(index[&child.key()]);
            }
        });
    }

    // Empty all the garbage before dropping any of it, so no drop runs
    // into an object still being emptied.
    let mut held = Vec::new();
    let mut freed = 0;
    for (node, live) in nodes.iter().zip(&live) {
        if !live {
            node.clear(&mut held);
            freed += 1;
        }
    }
    drop(nodes);
    drop(held);

    REGISTRY.with_borrow_mut(|r| {
        r.tracked.retain(|w| w.strong_count() > 0);
        r.since = 0;
        r.threshold = r.tracked.len().max(MIN_THRESHOLD);
    });
    freed
}
