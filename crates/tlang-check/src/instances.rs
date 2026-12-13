//! One entry per function per set of concrete parameter types.

use std::collections::{HashMap, VecDeque};

use tlang_syntax::{Diagnostic, Span};

use crate::hir;
use crate::ty::*;

/// A call that created an instance with types other than the declared ones.
pub(crate) struct Creator {
    pub caller: InstanceId,
    /// The function name at the call.
    pub callee: Span,
    /// Only the arguments whose concrete type differs from the parameter's.
    pub args: Vec<CreatorArg>,
    /// For a call through a function value: where the function became that
    /// value, the other half of how it got here.
    pub via: Option<Via>,
}

/// How a function reached a call through a function value.
pub(crate) struct Via {
    /// Where the function became a value.
    pub stored: Span,
    /// The function type it became there.
    pub stored_ty: Ty,
    /// The function type of the call.
    pub called_ty: Ty,
}

#[derive(Clone)]
pub(crate) struct CreatorArg {
    pub span: Span,
    /// The argument's variable name, if it is one.
    pub name: Option<String>,
    pub ty: Ty,
}

pub(crate) struct InstanceInfo {
    pub func: FuncId,
    pub args: Vec<Ty>,
    /// Checked with the declared parameter types.
    pub identity: bool,
    pub creators: Vec<Creator>,
    pub hir: Option<hir::Instance>,
    pub errors: Vec<Diagnostic>,
}

/// A call through a function value, in one instance: its static function
/// type, the concrete types it passes, and the version of each function that
/// can reach it.
pub(crate) struct ValueSite {
    pub callee: Ty,
    /// `None` for an extern's callback parameter: the host calls it.
    pub caller: Option<InstanceId>,
    pub span: Span,
    pub args: Vec<CreatorArg>,
    pub table: Vec<(FuncId, InstanceId)>,
}

#[derive(Default)]
pub(crate) struct Instances {
    pub list: Vec<InstanceInfo>,
    map: HashMap<(FuncId, Vec<Ty>), InstanceId>,
    pub queue: VecDeque<InstanceId>,
    /// Functions made into values: the function type each became, and where.
    pub value_funcs: Vec<(Ty, FuncId, Span)>,
    /// A value of the first function type was used as the second.
    pub value_edges: Vec<(Ty, Ty)>,
    pub sites: Vec<ValueSite>,
}

impl Instances {
    /// The instance of `func` for `args`, queued for checking if new.
    pub fn request(&mut self, func: FuncId, args: Vec<Ty>, creator: Option<Creator>) -> InstanceId {
        let identity = creator.is_none();
        let id = *self.map.entry((func, args.clone())).or_insert_with(|| {
            let id = InstanceId(self.list.len() as u32);
            self.list.push(InstanceInfo {
                func,
                args,
                identity,
                creators: Vec::new(),
                hir: None,
                errors: Vec::new(),
            });
            self.queue.push_back(id);
            id
        });
        if let Some(creator) = creator {
            self.list[id.index()].creators.push(creator);
        }
        id
    }
}
