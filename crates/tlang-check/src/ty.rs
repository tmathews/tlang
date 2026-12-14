macro_rules! id {
    ($($name:ident),*) => {$(
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(pub u32);

        impl $name {
            pub fn index(self) -> usize {
                self.0 as usize
            }
        }
    )*};
}

id!(
    SigId, EnumId, UnionId, OpaqueId, FuncId, ExternId, ConstId, InstanceId, LocalId
);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Ty {
    Int,
    Float,
    Bool,
    Str,
    Enum(EnumId),
    /// One of several sigs, told apart by `match` (`docs/syntax.md` §4.9).
    Union(UnionId),
    Opaque(OpaqueId),
    Sig(SigId),
    List(Box<Ty>),
    /// `[K: V]`, keyed by `int`, `str`, `bool` or an enum.
    Map(Box<Ty>, Box<Ty>),
    /// `func(T, U) R`: one compiled function, so its parameter types are
    /// exact. `R` is `Unit` for no return type.
    Func(Vec<Ty>, Box<Ty>),
    /// `task T`: work whose result arrives later. A bare `task` holds
    /// `Unit`.
    Task(Box<Ty>),
    /// The result of calling a function with no return type.
    Unit,
    /// Something already reported as an error. Compatible with everything so
    /// one mistake doesn't cascade into more.
    Error,
}

impl Ty {
    pub fn list(elem: Ty) -> Ty {
        Ty::List(Box::new(elem))
    }

    pub fn task(value: Ty) -> Ty {
        Ty::Task(Box::new(value))
    }

    pub fn map(key: Ty, value: Ty) -> Ty {
        Ty::Map(Box::new(key), Box::new(value))
    }

    /// Whether values of this type can key a map: compared by value, and
    /// never a float.
    pub fn is_map_key(&self) -> bool {
        matches!(self, Ty::Int | Ty::Str | Ty::Bool | Ty::Enum(_) | Ty::Error)
    }

    pub fn elem(&self) -> Option<&Ty> {
        match self {
            Ty::List(elem) => Some(elem),
            _ => None,
        }
    }

    pub fn is_error(&self) -> bool {
        *self == Ty::Error
    }

    /// Whether a parameter of this type is matched structurally, making the
    /// function generic over it (`docs/syntax.md` §5.1).
    pub fn contains_sig(&self) -> bool {
        match self {
            Ty::Sig(_) => true,
            Ty::List(elem) | Ty::Map(_, elem) => elem.contains_sig(),
            _ => false,
        }
    }

    pub fn is_numeric(&self) -> bool {
        matches!(self, Ty::Int | Ty::Float)
    }
}
