use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fmt;
use std::hash::{BuildHasherDefault, Hasher};
use std::mem::ManuallyDrop;
use std::ops::Deref;
use std::rc::Rc;

use tlang_check::ty::SigId;

use crate::task::TaskObj;

/// A runtime value. Sigs and lists are shared references (`docs/syntax.md`
/// §3); everything else is copied.
///
/// Laid out as two words, a tag and a payload, with no padding and every
/// payload in the second word: copying one is then two plain moves. With
/// Rust's layout a `bool` or enum payload sits inside the tag's word, and
/// copies are made of odd-sized pieces the CPU can't forward to the next
/// load.
#[derive(Clone)]
#[repr(C, u64)]
pub enum Value {
    /// The result of a call to a function with no return type, and the
    /// placeholder for required fields before construction fills them.
    Unit,
    Int(i64),
    Float(f64),
    Bool(bool),
    Str(Str),
    /// Variant index of an enum.
    Enum(u32),
    Sig(Rc<SigObj>),
    List(Rc<ListObj>),
    Map(Rc<MapObj>),
    /// A function value: the function's `FuncId`, or [`UNASSIGNED`]. Each
    /// call site picks the compiled version for the types it passes.
    Func(u32),
    /// A host-owned value (`opaque` in tl). Boxed so the pointer is thin.
    Opaque(Rc<Box<dyn Any>>),
    /// A `task`: work whose result arrives later.
    Task(Rc<TaskObj>),
    /// A sig, list or map looked into without being held: `p.vel`, on the
    /// way to `p.vel.x`. Only ever in a register of the VM, for the few
    /// instructions in which the object it was read from still holds it
    /// (`Op::GetFieldRef`); never in a field, a list or a map, and never
    /// given to the host.
    #[doc(hidden)]
    SigRef(Unowned<SigObj>),
    #[doc(hidden)]
    ListRef(Unowned<ListObj>),
    #[doc(hidden)]
    MapRef(Unowned<MapObj>),
}

// Two words: the tag, and a thin pointer or a number.
const _: () = assert!(std::mem::size_of::<Value>() == 16);

/// A reference that isn't counted: the same pointer as the `Rc` it was
/// taken from, so the VM reads an object through either without telling
/// them apart. Copying and dropping one do nothing.
pub struct Unowned<T>(ManuallyDrop<Rc<T>>);

impl<T> Unowned<T> {
    pub(crate) fn of(rc: &Rc<T>) -> Self {
        // SAFETY: a second `Rc` for the same object, never dropped, so the
        // count stays right. Reading through it is what needs care (`get`).
        Unowned(ManuallyDrop::new(unsafe { std::ptr::read(rc) }))
    }

    /// The object.
    ///
    /// # Safety
    /// Something must still hold it: see `Value::SigRef`.
    pub(crate) unsafe fn get(&self) -> &T {
        &self.0
    }
}

impl<T> Clone for Unowned<T> {
    fn clone(&self) -> Self {
        Unowned::of(&self.0)
    }
}

/// A string value. `Rc<str>` is a pointer and a length, which would make
/// every `Value` a word bigger; this is a thin pointer to the `Box<str>`.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Str(Rc<Box<str>>);

impl Deref for Str {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

impl From<&str> for Str {
    fn from(s: &str) -> Str {
        Str(Rc::new(s.into()))
    }
}

impl From<String> for Str {
    fn from(s: String) -> Str {
        Str(Rc::new(s.into_boxed_str()))
    }
}

impl fmt::Debug for Str {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&**self, f)
    }
}

impl fmt::Display for Str {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&**self, f)
    }
}

/// The function value nothing was assigned to: calling it does nothing.
pub const UNASSIGNED: u32 = u32::MAX;

pub struct SigObj {
    pub sig: SigId,
    /// The VM that made it: sig ids are only meaningful within one program,
    /// so a state from before a reload can't be passed to the new one.
    pub program: u32,
    pub fields: RefCell<Vec<Value>>,
}

pub struct ListObj {
    pub items: RefCell<Vec<Value>>,
    /// Set on lists held by top-level constants.
    pub frozen: Cell<bool>,
}

pub struct MapObj {
    pub entries: RefCell<MapData>,
    /// Set on maps held by top-level constants.
    pub frozen: Cell<bool>,
}

/// A map key: the types that compare by value and aren't floats.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum MapKey {
    Int(i64),
    Str(Str),
    Bool(bool),
    Enum(u32),
}

impl MapKey {
    pub fn from_value(value: &Value) -> MapKey {
        match value {
            Value::Int(v) => MapKey::Int(*v),
            Value::Str(v) => MapKey::Str(v.clone()),
            Value::Bool(v) => MapKey::Bool(*v),
            Value::Enum(v) => MapKey::Enum(*v),
            other => unreachable!("checked: {other:?} can't key a map"),
        }
    }

    pub fn to_value(&self) -> Value {
        match self {
            MapKey::Int(v) => Value::Int(*v),
            MapKey::Str(v) => Value::Str(v.clone()),
            MapKey::Bool(v) => Value::Bool(*v),
            MapKey::Enum(v) => Value::Enum(*v),
        }
    }
}

/// Hashes map keys: a multiply and rotate per word, as rustc's FxHash.
/// The default hasher (SipHash) resists collisions an attacker picks, which
/// scripts can't do, and costs several times as much on small keys.
#[derive(Default)]
pub(crate) struct KeyHasher(u64);

impl KeyHasher {
    fn add(&mut self, word: u64) {
        const K: u64 = 0xf135_7aea_2e62_a9c5;
        self.0 = (self.0.rotate_left(5) ^ word).wrapping_mul(K);
    }
}

impl Hasher for KeyHasher {
    fn write(&mut self, bytes: &[u8]) {
        let mut chunks = bytes.chunks_exact(8);
        for chunk in &mut chunks {
            self.add(u64::from_le_bytes(chunk.try_into().expect("8 bytes")));
        }
        let mut last = [0; 8];
        last[..chunks.remainder().len()].copy_from_slice(chunks.remainder());
        self.add(u64::from_le_bytes(last));
    }

    fn write_u8(&mut self, n: u8) {
        self.add(n as u64);
    }

    fn write_u32(&mut self, n: u32) {
        self.add(n as u64);
    }

    fn write_u64(&mut self, n: u64) {
        self.add(n);
    }

    fn write_i64(&mut self, n: i64) {
        self.add(n as u64);
    }

    fn write_usize(&mut self, n: usize) {
        self.add(n as u64);
    }

    fn finish(&self) -> u64 {
        // The low bits pick the bucket; the multiply leaves the best-mixed
        // bits at the top.
        self.0.rotate_left(26)
    }
}

/// Entries in insertion order, with an index by key. Replacing a key's
/// value keeps its place; removing shifts the later entries down.
#[derive(Clone, Default)]
pub struct MapData {
    entries: Vec<(MapKey, Value)>,
    index: Positions,
}

/// Each key's position in `MapData::entries`. Int keys from 0 up to
/// `dense`'s length are found in it directly, as in a Lua table's array
/// part; every other key is hashed.
#[derive(Clone, Default)]
struct Positions {
    /// For int key `k`: its position + 1, or 0 when it isn't in the map.
    dense: Vec<u32>,
    hashed: HashMap<MapKey, usize, BuildHasherDefault<KeyHasher>>,
}

impl Positions {
    /// The key's slot in `dense`, when it has one.
    fn slot(&self, key: &MapKey) -> Option<usize> {
        match *key {
            MapKey::Int(k) if (k as u64) < self.dense.len() as u64 => Some(k as usize),
            _ => None,
        }
    }

    fn get(&self, key: &MapKey) -> Option<usize> {
        match self.slot(key) {
            Some(k) => (self.dense[k] as usize).checked_sub(1),
            None if self.hashed.is_empty() => None,
            None => self.hashed.get(key).copied(),
        }
    }

    /// `get` for an int key, without a `MapKey` made for it unless it has
    /// to be hashed.
    #[inline]
    fn get_int(&self, k: i64) -> Option<usize> {
        if (k as u64) < self.dense.len() as u64 {
            (self.dense[k as usize] as usize).checked_sub(1)
        } else if self.hashed.is_empty() {
            None
        } else {
            self.hashed.get(&MapKey::Int(k)).copied()
        }
    }

    /// Record a new key at `position`, in a map that will have `count`
    /// entries.
    fn add(&mut self, key: &MapKey, position: usize, count: usize) {
        if let MapKey::Int(k) = *key {
            self.grow(k, count);
        }
        let stored = u32::try_from(position + 1).expect("map too large");
        match self.slot(key) {
            Some(k) => self.dense[k] = stored,
            None => {
                self.hashed.insert(key.clone(), position);
            }
        }
    }

    /// Lengthen `dense` to take int key `k`, if it stays at most about
    /// twice the entry count: then mostly full, it's smaller than hashing
    /// the same keys. Int keys already hashed in the new range move in.
    fn grow(&mut self, k: i64, count: usize) {
        let old = self.dense.len();
        let limit = 2 * count + 8;
        if k < old as i64 || k < 0 || k as u64 >= limit as u64 {
            return;
        }
        let len = (k as usize + 1).max((2 * old).min(limit));
        self.dense.resize(len, 0);
        let dense = &mut self.dense;
        self.hashed.retain(|key, position| match *key {
            MapKey::Int(j) if j >= old as i64 && (j as u64) < len as u64 => {
                dense[j as usize] = *position as u32 + 1;
                false
            }
            _ => true,
        });
    }

    fn remove(&mut self, key: &MapKey) -> Option<usize> {
        match self.slot(key) {
            Some(k) => (std::mem::take(&mut self.dense[k]) as usize).checked_sub(1),
            None => self.hashed.remove(key),
        }
    }

    /// Move a key's position one down, after an earlier entry was removed.
    fn shift_down(&mut self, key: &MapKey) {
        match self.slot(key) {
            Some(k) => self.dense[k] -= 1,
            None => *self.hashed.get_mut(key).expect("indexed") -= 1,
        }
    }
}

impl MapData {
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get(&self, key: &MapKey) -> Option<&Value> {
        self.index.get(key).map(|i| &self.entries[i].1)
    }

    pub fn contains(&self, key: &MapKey) -> bool {
        self.index.get(key).is_some()
    }

    /// `get` and `insert` for an int key: the VM's way in for the most
    /// common kind, which skips making a `MapKey`.
    #[inline]
    pub(crate) fn get_int(&self, k: i64) -> Option<&Value> {
        self.index.get_int(k).map(|i| &self.entries[i].1)
    }

    #[inline]
    pub(crate) fn insert_int(&mut self, k: i64, value: Value) {
        match self.index.get_int(k) {
            Some(i) => self.entries[i].1 = value,
            None => self.insert(MapKey::Int(k), value),
        }
    }

    pub fn insert(&mut self, key: MapKey, value: Value) {
        match self.index.get(&key) {
            Some(i) => self.entries[i].1 = value,
            None => {
                let position = self.entries.len();
                self.index.add(&key, position, position + 1);
                self.entries.push((key, value));
            }
        }
    }

    pub fn remove(&mut self, key: &MapKey) -> Option<Value> {
        let i = self.index.remove(key)?;
        let (_, value) = self.entries.remove(i);
        for (k, _) in &self.entries[i..] {
            self.index.shift_down(k);
        }
        Some(value)
    }

    pub fn entry(&self, i: usize) -> &(MapKey, Value) {
        &self.entries[i]
    }

    pub fn iter(&self) -> impl Iterator<Item = &(MapKey, Value)> {
        self.entries.iter()
    }
}

impl Value {
    pub fn str(s: &str) -> Value {
        Value::Str(s.into())
    }

    pub fn list(items: Vec<Value>) -> Value {
        Value::List(Rc::new(ListObj {
            items: RefCell::new(items),
            frozen: Cell::new(false),
        }))
    }

    pub fn opaque<T: Any>(value: T) -> Value {
        Value::Opaque(Rc::new(Box::new(value)))
    }

    // Accessors for natives. The checker guarantees argument types match the
    // `extern` declaration, so a mismatch is a bug in the host's binding.

    pub fn as_int(&self) -> i64 {
        match self {
            Value::Int(v) => *v,
            other => panic!("expected int, found {other:?}"),
        }
    }

    pub fn as_float(&self) -> f64 {
        match self {
            Value::Float(v) => *v,
            other => panic!("expected float, found {other:?}"),
        }
    }

    pub fn as_bool(&self) -> bool {
        match self {
            Value::Bool(v) => *v,
            other => panic!("expected bool, found {other:?}"),
        }
    }

    pub fn as_str(&self) -> &str {
        match self {
            Value::Str(v) => v,
            other => panic!("expected str, found {other:?}"),
        }
    }

    pub fn as_enum(&self) -> u32 {
        match self {
            Value::Enum(v) => *v,
            other => panic!("expected enum, found {other:?}"),
        }
    }

    pub fn as_opaque<T: Any>(&self) -> &T {
        match self {
            Value::Opaque(v) => (***v)
                .downcast_ref()
                .expect("opaque value of the wrong host type"),
            other => panic!("expected opaque, found {other:?}"),
        }
    }

    /// Whether it refers to something shared, which dropping it releases.
    pub(crate) fn is_ref(&self) -> bool {
        matches!(
            self,
            Value::Str(_)
                | Value::Sig(_)
                | Value::List(_)
                | Value::Map(_)
                | Value::Opaque(_)
                | Value::Task(_)
        )
    }

    /// `==` in tl: by value for primitives and strings, by identity for
    /// sigs, lists, tasks and opaque values.
    pub fn same(&self, other: &Value) -> bool {
        match (self, other) {
            (Value::Unit, Value::Unit) => true,
            (Value::Int(a), Value::Int(b)) => a == b,
            (Value::Float(a), Value::Float(b)) => a == b,
            (Value::Bool(a), Value::Bool(b)) => a == b,
            (Value::Str(a), Value::Str(b)) => a == b,
            (Value::Enum(a), Value::Enum(b)) => a == b,
            (Value::Sig(a), Value::Sig(b)) => Rc::ptr_eq(a, b),
            (Value::List(a), Value::List(b)) => Rc::ptr_eq(a, b),
            (Value::Map(a), Value::Map(b)) => Rc::ptr_eq(a, b),
            (Value::Func(a), Value::Func(b)) => a == b,
            (Value::Opaque(a), Value::Opaque(b)) => std::ptr::addr_eq(Rc::as_ptr(a), Rc::as_ptr(b)),
            (Value::Task(a), Value::Task(b)) => Rc::ptr_eq(a, b),
            _ => false,
        }
    }

    /// Freeze this list or map and every one inside it.
    pub(crate) fn freeze(&self) {
        match self {
            Value::List(list) => {
                list.frozen.set(true);
                for item in list.items.borrow().iter() {
                    item.freeze();
                }
            }
            Value::Map(map) => {
                map.frozen.set(true);
                for (_, value) in map.entries.borrow().iter() {
                    value.freeze();
                }
            }
            _ => {}
        }
    }
}

impl fmt::Debug for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Unit => f.write_str("()"),
            Value::Int(v) => write!(f, "{v}"),
            Value::Float(v) => write!(f, "{v:?}"),
            Value::Bool(v) => write!(f, "{v}"),
            Value::Str(v) => write!(f, "{v:?}"),
            Value::Enum(v) => write!(f, "enum#{v}"),
            Value::Sig(obj) => write!(f, "sig#{}{:?}", obj.sig.0, obj.fields.borrow()),
            Value::List(list) => write!(f, "{:?}", list.items.borrow()),
            Value::Map(map) => {
                let entries = map.entries.borrow();
                if entries.is_empty() {
                    return f.write_str("[:]");
                }
                f.write_str("[")?;
                for (i, (k, v)) in entries.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{:?}: {v:?}", k.to_value())?;
                }
                f.write_str("]")
            }
            Value::Func(i) => write!(f, "func#{i}"),
            Value::Opaque(_) => f.write_str("<opaque>"),
            Value::Task(task) => match task.value() {
                Some(Value::Unit) => f.write_str("task (done)"),
                Some(value) => write!(f, "task({value:?})"),
                None if task.is_running() => f.write_str("task (running)"),
                None => f.write_str("task (cancelled)"),
            },
            // Not read: what it refers to may be gone.
            Value::SigRef(_) | Value::ListRef(_) | Value::MapRef(_) => f.write_str("<unowned>"),
        }
    }
}
