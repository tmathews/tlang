//! Top-level declarations: collected from every file, resolved, and checked
//! for duplicates and cycles before any function body is looked at.

use std::collections::{HashMap, HashSet};

use tlang_syntax::{Diagnostic, Label, Span, ast};

use crate::hir;
use crate::ty::*;

#[derive(Clone, Debug, PartialEq)]
pub enum Decl {
    Builtin(Ty),
    Sig(SigId),
    Enum(EnumId),
    Union(UnionId),
    Opaque(OpaqueId),
    Func(FuncId),
    Extern(ExternId),
    Const(ConstId),
}

pub struct SigDef {
    /// The namespace of the file it's declared in: where its own names
    /// resolve from.
    pub namespace: Option<String>,
    pub name: String,
    pub span: Span,
    pub fields: Vec<FieldDef>,
    /// Fields that must be given when constructing: no default, and no
    /// default value exists for the type (`docs/syntax.md` §4.3).
    pub required: Vec<u32>,
    /// Whether a value of this sig can lead back to another of the same
    /// sig, through lists and maps: only these can form reference cycles,
    /// so only these are tracked by the VM's cycle collector.
    pub recursive: bool,
}

impl SigDef {
    pub fn field(&self, name: &str) -> Option<(u32, &FieldDef)> {
        self.fields
            .iter()
            .enumerate()
            .find(|(_, f)| f.name == name)
            .map(|(i, f)| (i as u32, f))
    }
}

pub struct FieldDef {
    pub name: String,
    pub ty: Ty,
    /// The field declaration, or the `..embed` that brought it in.
    pub span: Span,
    /// Where the field was declared, for embedded fields.
    pub origin: (SigId, u32),
    pub default_ast: Option<ast::Expr>,
    pub default: Option<hir::Expr>,
}

pub struct EnumDef {
    pub name: String,
    pub span: Span,
    pub variants: Vec<String>,
}

pub struct UnionDef {
    pub name: String,
    pub span: Span,
    /// Every member, `..` embeds flattened in, in order. The first gives
    /// the union's default.
    pub members: Vec<SigId>,
}

impl UnionDef {
    /// A member's place in the union, which bytes write.
    pub fn index_of(&self, sig: SigId) -> Option<u32> {
        self.members
            .iter()
            .position(|m| *m == sig)
            .map(|i| i as u32)
    }
}

pub struct OpaqueDef {
    pub name: String,
    pub span: Span,
}

pub struct ParamDef {
    pub name: String,
    pub span: Span,
    pub ty: Ty,
    pub ty_span: Span,
}

pub struct FuncDef {
    /// The namespace of the file it's declared in: where its own names
    /// resolve from.
    pub namespace: Option<String>,
    pub name: String,
    pub span: Span,
    pub params: Vec<ParamDef>,
    pub ret: Ty,
    /// Has a parameter matched structurally, so is instantiated per type.
    pub generic: bool,
    /// The type names its parameters introduce (`xs [T body]`), if any.
    /// `params` and `ret` then hold each name's bound in its place: the
    /// declared types.
    pub type_names: Option<TypeNames>,
    /// Location of the `ast::FuncDecl`: file index, item index.
    pub ast: (usize, usize),
}

impl FuncDef {
    /// The return type of the version for `args`: for a function whose
    /// return type uses a type name, the type that came in.
    pub fn ret_for(&self, args: &[Ty]) -> Ty {
        match &self.type_names {
            Some(names) => names
                .ret
                .subst(&names.bind(args).unwrap_or_else(|_| names.bounds())),
            None => self.ret.clone(),
        }
    }
}

/// The type names a function's parameters introduce, and where they're used.
#[derive(Clone, Debug)]
pub struct TypeNames {
    /// Each name, the sig it must satisfy, and where it's introduced.
    pub names: Vec<(String, SigId, Span)>,
    pub params: Vec<TyPat>,
    pub ret: TyPat,
}

/// Two parameters gave a type name different types.
pub struct NameConflict {
    pub name: u32,
    pub first: Ty,
    /// The first parameter that gave it, and the one that disagreed.
    pub params: (usize, usize),
}

impl TypeNames {
    /// Each name as its bound: what the declared-type version uses.
    pub fn bounds(&self) -> Vec<Ty> {
        self.names.iter().map(|(_, sig, _)| Ty::Sig(*sig)).collect()
    }

    /// What each name stands for, given the parameters' types.
    pub fn bind(&self, args: &[Ty]) -> Result<Vec<Ty>, NameConflict> {
        let mut found: Vec<Option<(Ty, usize)>> = vec![None; self.names.len()];
        for (i, (pat, arg)) in self.params.iter().zip(args).enumerate() {
            pat.bind(arg, i, &mut found)?;
        }
        Ok(found
            .into_iter()
            .zip(self.bounds())
            .map(|(found, bound)| found.map_or(bound, |(ty, _)| ty))
            .collect())
    }
}

/// A type in a signature that may use type names (`[T]`, `[str: T]`).
#[derive(Clone, Debug, PartialEq)]
pub enum TyPat {
    Ty(Ty),
    /// A type name, by index into [`TypeNames::names`].
    Name(u32),
    List(Box<TyPat>),
    Map(Ty, Box<TyPat>),
}

impl TyPat {
    pub fn subst(&self, types: &[Ty]) -> Ty {
        match self {
            TyPat::Ty(ty) => ty.clone(),
            TyPat::Name(i) => types[*i as usize].clone(),
            TyPat::List(inner) => Ty::list(inner.subst(types)),
            TyPat::Map(key, value) => Ty::map(key.clone(), value.subst(types)),
        }
    }

    fn bind(
        &self,
        actual: &Ty,
        param: usize,
        found: &mut [Option<(Ty, usize)>],
    ) -> Result<(), NameConflict> {
        match (self, actual) {
            // Mismatches are reported by the call's own checks.
            (_, Ty::Error) => Ok(()),
            (TyPat::Name(i), _) => match &found[*i as usize] {
                None => {
                    found[*i as usize] = Some((actual.clone(), param));
                    Ok(())
                }
                Some((first, _)) if first == actual => Ok(()),
                Some((first, first_param)) => Err(NameConflict {
                    name: *i,
                    first: first.clone(),
                    params: (*first_param, param),
                }),
            },
            (TyPat::List(inner), Ty::List(actual)) => inner.bind(actual, param, found),
            (TyPat::Map(_, inner), Ty::Map(_, actual)) => inner.bind(actual, param, found),
            _ => Ok(()),
        }
    }
}

pub struct ExternDef {
    pub name: String,
    pub span: Span,
    pub params: Vec<ParamDef>,
    pub ret: Ty,
}

/// A `test` block: checked and compiled like a function with no
/// parameters, but nameless to scripts, so it can't be called.
pub struct TestDef {
    pub name: String,
    pub span: Span,
    pub func: FuncId,
}

pub struct ConstDef {
    /// The namespace of the file it's declared in: where its own names
    /// resolve from.
    pub namespace: Option<String>,
    pub name: String,
    pub span: Span,
    pub ty: Ty,
    pub value: Option<hir::Expr>,
    pub ast: (usize, usize),
}

#[derive(Default)]
pub struct Decls {
    pub names: HashMap<String, Decl>,
    pub sigs: Vec<SigDef>,
    pub enums: Vec<EnumDef>,
    pub unions: Vec<UnionDef>,
    pub opaques: Vec<OpaqueDef>,
    pub funcs: Vec<FuncDef>,
    pub externs: Vec<ExternDef>,
    pub consts: Vec<ConstDef>,
    pub tests: Vec<TestDef>,
    /// Spans of each top-level name, for "first declared here".
    spans: HashMap<String, Span>,
}

/// How deeply `satisfies` matches sig-typed fields.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Depth {
    /// Nested sigs match structurally (function parameters).
    Structural,
    /// Nested sigs must be identical (copy construction shares them).
    Exact,
}

impl Decls {
    pub fn ty_name(&self, ty: &Ty) -> String {
        match ty {
            Ty::Int => "int".into(),
            Ty::Float => "float".into(),
            Ty::Bool => "bool".into(),
            Ty::Str => "str".into(),
            Ty::Enum(id) => self.enums[id.index()].name.clone(),
            Ty::Union(id) => self.unions[id.index()].name.clone(),
            Ty::Opaque(id) => self.opaques[id.index()].name.clone(),
            Ty::Sig(id) => self.sigs[id.index()].name.clone(),
            Ty::List(elem) => format!("[{}]", self.ty_name(elem)),
            Ty::Map(key, value) => format!("[{}: {}]", self.ty_name(key), self.ty_name(value)),
            Ty::Func(params, ret) => {
                let params: Vec<String> = params.iter().map(|p| self.ty_name(p)).collect();
                let ret = if **ret == Ty::Unit {
                    String::new()
                } else {
                    format!(" {}", self.ty_name(ret))
                };
                format!("func({}){ret}", params.join(", "))
            }
            Ty::Task(value) if **value == Ty::Unit => "task".into(),
            Ty::Task(value) => format!("task {}", self.ty_name(value)),
            Ty::Unit => "nothing".into(),
            Ty::Error => "{error}".into(),
        }
    }

    pub fn sig(&self, id: SigId) -> &SigDef {
        &self.sigs[id.index()]
    }

    /// What `name` means from inside namespace `ns` (`None`: the root).
    /// `ns::name` is that namespace's name; `::name` is the root's; a bare
    /// name is the current namespace's own, else the root's.
    pub fn lookup(&self, name: &str, ns: Option<&str>) -> Option<&Decl> {
        if let Some(root) = name.strip_prefix("::") {
            return self.names.get(root);
        }
        if name.contains("::") {
            return self.names.get(name);
        }
        if let Some(ns) = ns {
            if let Some(decl) = self.names.get(&format!("{ns}::{name}")) {
                return Some(decl);
            }
        }
        self.names.get(name)
    }

    /// An error for a `name` that doesn't resolve, suggesting near names
    /// among `candidates` (qualified keys). For `ns::name` it says whether the
    /// namespace exists at all.
    pub fn unknown<'a>(
        &'a self,
        what: &str,
        name: &str,
        span: Span,
        candidates: impl Iterator<Item = &'a str>,
    ) -> Diagnostic {
        let qualified = name.trim_start_matches("::");
        if let Some((ns, short)) = qualified.split_once("::") {
            let prefix = format!("{ns}::");
            if !self.names.keys().any(|k| k.starts_with(&prefix)) {
                return Diagnostic::error(format!("there's no namespace `{ns}`"))
                    .with_label(Label::primary(span, ""));
            }
            let inside: Vec<&str> = candidates.filter_map(|c| c.strip_prefix(&prefix)).collect();
            return with_suggestion(
                Diagnostic::error(format!("`{ns}` has no {what} `{short}`"))
                    .with_label(Label::primary(span, "")),
                short,
                inside.into_iter(),
            );
        }
        let diag = Diagnostic::error(format!("unknown {what} `{name}`"))
            .with_label(Label::primary(span, ""));
        // Declared in a namespace: say how to reach it.
        let suffix = format!("::{name}");
        let mut elsewhere: Vec<&str> = self
            .names
            .keys()
            .filter(|k| k.ends_with(&suffix))
            .map(String::as_str)
            .collect();
        elsewhere.sort();
        if !elsewhere.is_empty() {
            let names: Vec<String> = elsewhere.iter().map(|n| format!("`{n}`")).collect();
            return diag.with_note(format!(
                "help: it's in a namespace; write {}",
                names.join(" or ")
            ));
        }
        with_suggestion(diag, name, candidates)
    }

    pub fn resolve_type(
        &self,
        ty: &ast::Type,
        ns: Option<&str>,
        errors: &mut Vec<Diagnostic>,
    ) -> Ty {
        self.resolve_type_with(ty, ns, &[], errors)
    }

    /// Resolve a type where some type names stand for types: in a function
    /// body, the names its parameters introduced.
    pub fn resolve_type_with(
        &self,
        ty: &ast::Type,
        ns: Option<&str>,
        names: &[(String, Ty)],
        errors: &mut Vec<Diagnostic>,
    ) -> Ty {
        match ty {
            ast::Type::List(inner, _) => Ty::list(self.resolve_type_with(inner, ns, names, errors)),
            ast::Type::Func(params, ret, _) => Ty::Func(
                params
                    .iter()
                    .map(|p| self.resolve_type_with(p, ns, names, errors))
                    .collect(),
                Box::new(match ret {
                    Some(ret) => self.resolve_type_with(ret, ns, names, errors),
                    None => Ty::Unit,
                }),
            ),
            ast::Type::Task(value, _) => Ty::task(match value {
                Some(value) => self.resolve_type_with(value, ns, names, errors),
                None => Ty::Unit,
            }),
            ast::Type::Bound(name, bound) => {
                errors.push(
                    Diagnostic::error(format!("`{} {}` can't name a type here", name.name, bound.name))
                        .with_label(Label::primary(ty.span(), ""))
                        .with_note(format!(
                            "type names are introduced in a function's parameters, and used after: `func f(x {} {}) {}`",
                            name.name, bound.name, name.name
                        )),
                );
                self.resolve_type_with(&ast::Type::Named(bound.clone()), ns, names, errors)
            }
            ast::Type::Map(key, value, _) => {
                let key_ty = self.resolve_type_with(key, ns, names, errors);
                if !key_ty.is_map_key() {
                    errors.push(
                        Diagnostic::error(format!("`{}` can't key a map", self.ty_name(&key_ty)))
                            .with_label(Label::primary(key.span(), ""))
                            .with_note("map keys are `int`, `str`, `bool` or an enum"),
                    );
                }
                Ty::map(key_ty, self.resolve_type_with(value, ns, names, errors))
            }
            ast::Type::Named(name) if names.iter().any(|(n, _)| *n == name.name) => names
                .iter()
                .find(|(n, _)| *n == name.name)
                .map(|(_, ty)| ty.clone())
                .expect("found above"),
            ast::Type::Named(name) => match self.lookup(&name.name, ns) {
                Some(Decl::Builtin(ty)) => ty.clone(),
                Some(Decl::Sig(id)) => Ty::Sig(*id),
                Some(Decl::Enum(id)) => Ty::Enum(*id),
                Some(Decl::Union(id)) => Ty::Union(*id),
                Some(Decl::Opaque(id)) => Ty::Opaque(*id),
                Some(Decl::Func(_) | Decl::Extern(_)) => {
                    errors.push(
                        Diagnostic::error(format!("`{}` is a function, not a type", name.name))
                            .with_label(Label::primary(name.span, "")),
                    );
                    Ty::Error
                }
                Some(Decl::Const(_)) => {
                    errors.push(
                        Diagnostic::error(format!("`{}` is a constant, not a type", name.name))
                            .with_label(Label::primary(name.span, "")),
                    );
                    Ty::Error
                }
                None => {
                    let types = self.names.iter().filter_map(|(n, d)| match d {
                        Decl::Builtin(_)
                        | Decl::Sig(_)
                        | Decl::Enum(_)
                        | Decl::Union(_)
                        | Decl::Opaque(_) => Some(n.as_str()),
                        _ => None,
                    });
                    errors.push(self.unknown("type", &name.name, name.span, types));
                    Ty::Error
                }
            },
        }
    }

    /// Whether a value of type `actual` can be used where `wanted` is
    /// expected under structural matching. On failure, says why.
    pub fn satisfies(&self, actual: &Ty, wanted: &Ty, depth: Depth) -> Result<(), String> {
        self.satisfies_inner(actual, wanted, depth, &mut HashSet::new())
    }

    fn satisfies_inner(
        &self,
        actual: &Ty,
        wanted: &Ty,
        depth: Depth,
        assumed: &mut HashSet<(SigId, SigId)>,
    ) -> Result<(), String> {
        if actual == wanted || actual.is_error() || wanted.is_error() {
            return Ok(());
        }
        match (actual, wanted) {
            (Ty::Sig(a), Ty::Sig(w)) => {
                // Sigs can refer to each other through lists; assume a pair
                // being checked further up matches, so recursion ends.
                if !assumed.insert((*a, *w)) {
                    return Ok(());
                }
                let (actual_sig, wanted_sig) = (self.sig(*a), self.sig(*w));
                for field in &wanted_sig.fields {
                    let Some((_, have)) = actual_sig.field(&field.name) else {
                        return Err(format!(
                            "`{}` is missing field `{} {}`",
                            actual_sig.name,
                            field.name,
                            self.ty_name(&field.ty)
                        ));
                    };
                    let nested = depth == Depth::Structural && field.ty.contains_sig();
                    let ok = if nested {
                        self.satisfies_inner(&have.ty, &field.ty, depth, assumed)
                            .is_ok()
                    } else {
                        have.ty == field.ty || have.ty.is_error() || field.ty.is_error()
                    };
                    if !ok {
                        return Err(format!(
                            "`{}.{}` is `{}`, but `{}` needs `{}`",
                            actual_sig.name,
                            field.name,
                            self.ty_name(&have.ty),
                            wanted_sig.name,
                            self.ty_name(&field.ty)
                        ));
                    }
                }
                Ok(())
            }
            (Ty::List(a), Ty::List(w)) => self
                .satisfies_inner(a, w, depth, assumed)
                .map_err(|reason| format!("list elements don't match: {reason}")),
            (Ty::Map(ak, av), Ty::Map(wk, wv)) if ak == wk => self
                .satisfies_inner(av, wv, depth, assumed)
                .map_err(|reason| format!("map values don't match: {reason}")),
            _ => Err(format!(
                "expected `{}`, found `{}`",
                self.ty_name(wanted),
                self.ty_name(actual)
            )),
        }
    }
}

/// Add "did you mean" if a candidate is close to `name`.
pub fn with_suggestion<'a>(
    diag: Diagnostic,
    name: &str,
    candidates: impl Iterator<Item = &'a str>,
) -> Diagnostic {
    match closest(name, candidates) {
        Some(best) => diag.with_note(format!("help: did you mean `{best}`?")),
        None => diag,
    }
}

fn closest<'a>(name: &str, candidates: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    // Single letters are too short to guess at; otherwise allow about one
    // edit per three characters (a swapped pair counts as two).
    let len = name.chars().count();
    if len < 3 {
        return None;
    }
    let limit = len.div_ceil(3);
    candidates
        .filter(|c| *c != name)
        .map(|c| (edit_distance(name, c), c))
        .filter(|(d, _)| *d <= limit)
        .min()
        .map(|(_, c)| c)
}

fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut row = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != *cb);
            row.push((prev[j] + cost).min(prev[j + 1] + 1).min(row[j] + 1));
        }
        prev = row;
    }
    prev[b.len()]
}

// ---- Collection ----

pub fn collect(files: &[ast::File], diags: &mut Vec<Diagnostic>) -> Decls {
    let mut decls = Decls::default();
    for (name, ty) in [
        ("int", Ty::Int),
        ("float", Ty::Float),
        ("bool", Ty::Bool),
        ("str", Ty::Str),
    ] {
        decls.names.insert(name.into(), Decl::Builtin(ty));
    }

    // Pass 1: register every name so declarations can refer to each other
    // in any order.
    let mut sig_asts = Vec::new();
    let mut enum_asts = Vec::new();
    let mut union_asts = Vec::new();
    let mut func_asts = Vec::new();
    let mut extern_asts = Vec::new();
    for (file_index, file) in files.iter().enumerate() {
        let ns = file.namespace.as_ref().map(|n| n.name.clone());
        // A namespaced file's names are `ns::name`.
        let qualified = |name: &str| match &ns {
            Some(ns) => format!("{ns}::{name}"),
            None => name.to_string(),
        };
        for (item_index, item) in file.items.iter().enumerate() {
            let (name, decl) = match item {
                ast::Item::Sig(s) => {
                    let id = SigId(decls.sigs.len() as u32);
                    decls.sigs.push(SigDef {
                        name: qualified(&s.name.name),
                        namespace: ns.clone(),
                        span: s.name.span,
                        fields: Vec::new(),
                        required: Vec::new(),
                        recursive: false,
                    });
                    sig_asts.push(s);
                    (&s.name, Decl::Sig(id))
                }
                ast::Item::Enum(e) => {
                    let id = EnumId(decls.enums.len() as u32);
                    decls.enums.push(EnumDef {
                        name: qualified(&e.name.name),
                        span: e.name.span,
                        variants: Vec::new(),
                    });
                    enum_asts.push(e);
                    (&e.name, Decl::Enum(id))
                }
                ast::Item::Union(u) => {
                    let id = UnionId(decls.unions.len() as u32);
                    decls.unions.push(UnionDef {
                        name: qualified(&u.name.name),
                        span: u.name.span,
                        members: Vec::new(),
                    });
                    union_asts.push((u, ns.clone()));
                    (&u.name, Decl::Union(id))
                }
                ast::Item::Opaque(o) => {
                    let id = OpaqueId(decls.opaques.len() as u32);
                    decls.opaques.push(OpaqueDef {
                        name: qualified(&o.name.name),
                        span: o.name.span,
                    });
                    (&o.name, Decl::Opaque(id))
                }
                ast::Item::Func(f) => {
                    let id = FuncId(decls.funcs.len() as u32);
                    decls.funcs.push(FuncDef {
                        name: qualified(&f.sig.name.name),
                        namespace: ns.clone(),
                        span: f.sig.name.span,
                        params: Vec::new(),
                        ret: Ty::Unit,
                        generic: false,
                        type_names: None,
                        ast: (file_index, item_index),
                    });
                    func_asts.push((id, &f.sig));
                    (&f.sig.name, Decl::Func(id))
                }
                ast::Item::Extern(e) => {
                    let id = ExternId(decls.externs.len() as u32);
                    decls.externs.push(ExternDef {
                        name: qualified(&e.sig.name.name),
                        span: e.sig.name.span,
                        params: Vec::new(),
                        ret: Ty::Unit,
                    });
                    extern_asts.push((&e.sig, ns.clone()));
                    (&e.sig.name, Decl::Extern(id))
                }
                ast::Item::Test(t) => {
                    if let Some(first) = decls.tests.iter().find(|d| d.name == t.name) {
                        diags.push(duplicate("test", &t.name, t.name_span, first.span));
                    }
                    let func = FuncId(decls.funcs.len() as u32);
                    decls.funcs.push(FuncDef {
                        name: format!("test {:?}", t.name),
                        namespace: ns.clone(),
                        span: t.name_span,
                        params: Vec::new(),
                        ret: Ty::Unit,
                        generic: false,
                        type_names: None,
                        ast: (file_index, item_index),
                    });
                    decls.tests.push(TestDef {
                        name: t.name.clone(),
                        span: t.name_span,
                        func,
                    });
                    // Tests have no name in scope.
                    continue;
                }
                ast::Item::Const(c) => {
                    let id = ConstId(decls.consts.len() as u32);
                    decls.consts.push(ConstDef {
                        name: qualified(&c.name.name),
                        namespace: ns.clone(),
                        span: c.name.span,
                        ty: Ty::Error,
                        value: None,
                        ast: (file_index, item_index),
                    });
                    (&c.name, Decl::Const(id))
                }
            };
            decls.register(name, qualified(&name.name), decl, diags);
        }
    }

    for (id, e) in enum_asts.iter().enumerate() {
        let mut seen: HashMap<&str, Span> = HashMap::new();
        for variant in &e.variants {
            if let Some(first) = seen.insert(&variant.name, variant.span) {
                diags.push(duplicate("variant", &variant.name, variant.span, first));
            }
        }
        decls.enums[id].variants = e.variants.iter().map(|v| v.name.clone()).collect();
    }

    resolve_unions(&mut decls, &union_asts, diags);

    let mut resolver = SigResolver {
        state: vec![State::Todo; sig_asts.len()],
        asts: &sig_asts,
    };
    for id in 0..sig_asts.len() {
        resolver.resolve(&mut decls, SigId(id as u32), diags);
    }
    check_containment(&decls, diags);
    compute_required(&mut decls);
    compute_recursive(&mut decls);

    // By id, not position: tests have entries in `funcs` too.
    for &(id, sig) in &func_asts {
        let ns = decls.funcs[id.index()].namespace.clone();
        let (params, ret, type_names) = decls.resolve_signature(sig, ns.as_deref(), true, diags);
        let def = &mut decls.funcs[id.index()];
        def.generic = params.iter().any(|p| p.ty.contains_sig());
        def.params = params;
        def.ret = ret;
        def.type_names = type_names;
    }
    for (id, (sig, ns)) in extern_asts.iter().enumerate() {
        // Natives have fixed layouts: no type names.
        let (params, ret, _) = decls.resolve_signature(sig, ns.as_deref(), false, diags);
        decls.externs[id].params = params;
        decls.externs[id].ret = ret;
    }
    decls
}

/// Each union's members: its sigs, with `..` embeds' members flattened in
/// where they're written. An embed of an embed is followed; a union reaching
/// itself is an error.
fn resolve_unions(
    decls: &mut Decls,
    asts: &[(&ast::UnionDecl, Option<String>)],
    diags: &mut Vec<Diagnostic>,
) {
    #[derive(Clone, Copy, PartialEq)]
    enum State {
        Todo,
        Busy,
        Done,
    }
    fn resolve(
        decls: &mut Decls,
        asts: &[(&ast::UnionDecl, Option<String>)],
        state: &mut [State],
        id: usize,
        diags: &mut Vec<Diagnostic>,
    ) {
        if state[id] != State::Todo {
            return;
        }
        state[id] = State::Busy;
        let (u, ns) = &asts[id];
        // Each member with where it was written, for duplicates.
        let mut members: Vec<(SigId, Span)> = Vec::new();
        let mut add = |sig: SigId, span: Span, decls: &Decls, diags: &mut Vec<Diagnostic>| {
            if let Some((_, first)) = members.iter().find(|(m, _)| *m == sig) {
                diags.push(
                    Diagnostic::error(format!(
                        "`{}` is in union `{}` twice",
                        decls.sig(sig).name,
                        u.name.name
                    ))
                    .with_label(Label::primary(span, ""))
                    .with_label(Label::secondary(*first, "already a member here")),
                );
            } else {
                members.push((sig, span));
            }
        };
        for member in &u.members {
            match member {
                ast::UnionMember::Sig(name) => match decls.lookup(&name.name, ns.as_deref()) {
                    Some(Decl::Sig(sig)) => {
                        let sig = *sig;
                        add(sig, name.span, decls, diags);
                    }
                    Some(Decl::Union(_)) => diags.push(
                        Diagnostic::error(format!("`{}` is a union, not a sig", name.name))
                            .with_label(Label::primary(name.span, ""))
                            .with_note(format!(
                                "help: to take in its members, embed it: `..{}`",
                                name.name
                            )),
                    ),
                    Some(_) => diags.push(
                        Diagnostic::error(format!("`{}` isn't a sig", name.name))
                            .with_label(Label::primary(name.span, ""))
                            .with_note("a union's members are sigs"),
                    ),
                    None => {
                        let sigs = decls.names.iter().filter_map(|(n, d)| match d {
                            Decl::Sig(_) => Some(n.as_str()),
                            _ => None,
                        });
                        diags.push(decls.unknown("sig", &name.name, name.span, sigs));
                    }
                },
                ast::UnionMember::Embed { name, span } => {
                    match decls.lookup(&name.name, ns.as_deref()).cloned() {
                        Some(Decl::Union(other)) => {
                            if state[other.index()] == State::Busy {
                                diags.push(
                                    Diagnostic::error(format!(
                                        "union `{}` takes in itself",
                                        u.name.name
                                    ))
                                    .with_label(Label::primary(*span, ""))
                                    .with_note(
                                        "a union can't embed itself, directly or through others",
                                    ),
                                );
                                continue;
                            }
                            resolve(decls, asts, state, other.index(), diags);
                            for sig in decls.unions[other.index()].members.clone() {
                                add(sig, *span, decls, diags);
                            }
                        }
                        Some(Decl::Sig(_)) => diags.push(
                            Diagnostic::error(format!("`{}` is a sig, not a union", name.name))
                                .with_label(Label::primary(*span, ""))
                                .with_note(format!(
                                    "help: a sig is a member as it is: `{}`",
                                    name.name
                                )),
                        ),
                        Some(_) => diags.push(
                            Diagnostic::error(format!("`{}` isn't a union", name.name))
                                .with_label(Label::primary(*span, "")),
                        ),
                        None => {
                            let unions = decls.names.iter().filter_map(|(n, d)| match d {
                                Decl::Union(_) => Some(n.as_str()),
                                _ => None,
                            });
                            diags.push(decls.unknown("union", &name.name, name.span, unions));
                        }
                    }
                }
            }
        }
        decls.unions[id].members = members.into_iter().map(|(m, _)| m).collect();
        state[id] = State::Done;
    }
    let mut state = vec![State::Todo; asts.len()];
    for id in 0..asts.len() {
        resolve(decls, asts, &mut state, id, diags);
    }
}

fn duplicate(what: &str, name: &str, span: Span, first: Span) -> Diagnostic {
    Diagnostic::error(format!("{what} `{name}` is declared twice"))
        .with_label(Label::primary(span, ""))
        .with_label(Label::secondary(first, "first declared here"))
}

impl Decls {
    fn register(
        &mut self,
        name: &ast::Ident,
        key: String,
        decl: Decl,
        diags: &mut Vec<Diagnostic>,
    ) {
        if let Some(Decl::Builtin(_)) = self.names.get(&name.name) {
            diags.push(
                Diagnostic::error(format!(
                    "`{}` is a built-in type and can't be redeclared",
                    name.name
                ))
                .with_label(Label::primary(name.span, "")),
            );
            return;
        }
        if let Some(&first) = self.spans.get(&key) {
            diags.push(duplicate("name", &key, name.span, first));
            return;
        }
        self.spans.insert(key.clone(), name.span);
        self.names.insert(key, decl);
    }

    /// A function's parameters and return type, and the type names its
    /// parameters introduce if `names_allowed`.
    fn resolve_signature(
        &self,
        sig: &ast::FuncSig,
        ns: Option<&str>,
        names_allowed: bool,
        diags: &mut Vec<Diagnostic>,
    ) -> (Vec<ParamDef>, Ty, Option<TypeNames>) {
        if !names_allowed {
            let params = sig
                .params
                .iter()
                .map(|p| ParamDef {
                    name: p.name.name.clone(),
                    span: p.name.span,
                    ty: self.resolve_type(&p.ty, ns, diags),
                    ty_span: p.ty.span(),
                })
                .collect();
            let ret = sig
                .ret
                .as_ref()
                .map_or(Ty::Unit, |ty| self.resolve_type(ty, ns, diags));
            return (params, ret, None);
        }

        let mut names = Vec::new();
        let mut seen: HashMap<&str, Span> = HashMap::new();
        let mut pats = Vec::new();
        for p in &sig.params {
            if let Some(first) = seen.insert(&p.name.name, p.name.span) {
                diags.push(duplicate("parameter", &p.name.name, p.name.span, first));
            }
            pats.push(self.resolve_pat(&p.ty, ns, &mut names, true, diags));
        }
        let ret_pat = match &sig.ret {
            Some(ty) => self.resolve_pat(ty, ns, &mut names, false, diags),
            None => TyPat::Ty(Ty::Unit),
        };
        let names = TypeNames {
            names,
            params: pats,
            ret: ret_pat,
        };
        let bounds = names.bounds();
        let params = sig
            .params
            .iter()
            .zip(&names.params)
            .map(|(p, pat)| ParamDef {
                name: p.name.name.clone(),
                span: p.name.span,
                ty: pat.subst(&bounds),
                ty_span: p.ty.span(),
            })
            .collect();
        let ret = names.ret.subst(&bounds);
        let names = (!names.names.is_empty()).then_some(names);
        (params, ret, names)
    }

    /// A signature type, introducing type names (`T body`) where
    /// `introduce` allows and using those already introduced.
    fn resolve_pat(
        &self,
        ty: &ast::Type,
        ns: Option<&str>,
        names: &mut Vec<(String, SigId, Span)>,
        introduce: bool,
        diags: &mut Vec<Diagnostic>,
    ) -> TyPat {
        let index = |names: &[(String, SigId, Span)], name: &str| {
            names.iter().position(|(n, ..)| n == name)
        };
        match ty {
            ast::Type::Bound(name, bound) if introduce => {
                let bound_ty = self.resolve_type(&ast::Type::Named(bound.clone()), ns, diags);
                let Ty::Sig(sig) = bound_ty else {
                    if !bound_ty.is_error() {
                        diags.push(
                            Diagnostic::error(format!(
                                "`{}` must stand for a sig, and `{}` isn't one",
                                name.name,
                                self.ty_name(&bound_ty)
                            ))
                            .with_label(Label::primary(bound.span, ""))
                            .with_note("a type name stands for whatever sig came in that satisfies its bound"),
                        );
                    }
                    return TyPat::Ty(bound_ty);
                };
                if let Some(i) = index(names, &name.name) {
                    diags.push(duplicate("type name", &name.name, name.span, names[i].2));
                } else if let Some(
                    Decl::Builtin(_) | Decl::Sig(_) | Decl::Enum(_) | Decl::Opaque(_),
                ) = self.lookup(&name.name, ns)
                {
                    diags.push(
                        Diagnostic::error(format!("`{}` is already a type", name.name))
                            .with_label(Label::primary(name.span, "a type name must be new"))
                            .with_note(format!("help: pick another name, like `T {}`", bound.name)),
                    );
                    return TyPat::Ty(Ty::Sig(sig));
                }
                names.push((name.name.clone(), sig, name.span));
                TyPat::Name(names.len() as u32 - 1)
            }
            ast::Type::Named(name) if index(names, &name.name).is_some() => {
                TyPat::Name(index(names, &name.name).expect("found above") as u32)
            }
            ast::Type::List(inner, _) => {
                match self.resolve_pat(inner, ns, names, introduce, diags) {
                    TyPat::Ty(ty) => TyPat::Ty(Ty::list(ty)),
                    pat => TyPat::List(Box::new(pat)),
                }
            }
            ast::Type::Map(key, value, _) => {
                let key = self.resolve_type(key, ns, diags);
                match self.resolve_pat(value, ns, names, introduce, diags) {
                    TyPat::Ty(ty) => TyPat::Ty(Ty::map(key, ty)),
                    pat => TyPat::Map(key, Box::new(pat)),
                }
            }
            _ => {
                // A function type has one fixed type, so it can't follow
                // the arguments.
                fn mentions(ty: &ast::Type, names: &[(String, SigId, Span)]) -> Option<Span> {
                    match ty {
                        ast::Type::Named(n) => names
                            .iter()
                            .any(|(name, ..)| *name == n.name)
                            .then_some(n.span),
                        ast::Type::Bound(..) => None,
                        ast::Type::List(inner, _) => mentions(inner, names),
                        ast::Type::Map(key, value, _) => {
                            mentions(key, names).or_else(|| mentions(value, names))
                        }
                        ast::Type::Func(params, ret, _) => params
                            .iter()
                            .chain(ret.as_deref())
                            .find_map(|t| mentions(t, names)),
                        ast::Type::Task(value, _) => {
                            value.as_deref().and_then(|t| mentions(t, names))
                        }
                    }
                }
                if let Some(at) = mentions(ty, names) {
                    let (what, why) = match ty {
                        ast::Type::Task(..) => (
                            "a task type",
                            "a task has one type, but a type name follows each call's arguments",
                        ),
                        _ => (
                            "a function type",
                            "a function value has one type, but a type name follows each call's arguments",
                        ),
                    };
                    diags.push(
                        Diagnostic::error(format!("{what} can't use a type name"))
                            .with_label(Label::primary(at, ""))
                            .with_note(why)
                            .with_note("help: write the sig it must satisfy instead"),
                    );
                }
                let known: Vec<(String, Ty)> = names
                    .iter()
                    .map(|(n, sig, _)| (n.clone(), Ty::Sig(*sig)))
                    .collect();
                TyPat::Ty(self.resolve_type_with(ty, ns, &known, diags))
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Todo,
    InProgress,
    Done,
}

/// Resolves sig fields, expanding `..embed` depth first.
struct SigResolver<'a> {
    state: Vec<State>,
    asts: &'a [&'a ast::SigDecl],
}

impl SigResolver<'_> {
    fn resolve(&mut self, decls: &mut Decls, id: SigId, diags: &mut Vec<Diagnostic>) {
        if self.state[id.index()] != State::Todo {
            return;
        }
        self.state[id.index()] = State::InProgress;
        let ast = self.asts[id.index()];
        let ns = decls.sigs[id.index()].namespace.clone();
        let mut fields: Vec<FieldDef> = Vec::new();
        for member in &ast.members {
            match member {
                ast::SigMember::Field(f) => fields.push(FieldDef {
                    name: f.name.name.clone(),
                    ty: decls.resolve_type(&f.ty, ns.as_deref(), diags),
                    span: f.span,
                    origin: (id, fields.len() as u32),
                    default_ast: f.default.clone(),
                    default: None,
                }),
                ast::SigMember::Embed { name, span } => {
                    let embedded = match decls.lookup(&name.name, ns.as_deref()) {
                        Some(Decl::Sig(e)) => *e,
                        Some(_) => {
                            diags.push(
                                Diagnostic::error(format!("`{}` is not a sig", name.name))
                                    .with_label(Label::primary(
                                        name.span,
                                        "only sigs can be embedded",
                                    )),
                            );
                            continue;
                        }
                        None => {
                            diags.push(
                                Diagnostic::error(format!("unknown sig `{}`", name.name))
                                    .with_label(Label::primary(name.span, "")),
                            );
                            continue;
                        }
                    };
                    if self.state[embedded.index()] == State::InProgress {
                        diags.push(
                            Diagnostic::error(format!("sig `{}` embeds itself", ast.name.name))
                                .with_label(Label::primary(
                                    *span,
                                    "this leads back to the same sig",
                                )),
                        );
                        continue;
                    }
                    self.resolve(decls, embedded, diags);
                    for f in &decls.sigs[embedded.index()].fields {
                        fields.push(FieldDef {
                            name: f.name.clone(),
                            ty: f.ty.clone(),
                            span: *span,
                            origin: f.origin,
                            default_ast: None,
                            default: None,
                        });
                    }
                }
            }
        }

        let mut seen: HashMap<&str, Span> = HashMap::new();
        for f in &fields {
            if let Some(first) = seen.insert(&f.name, f.span) {
                diags.push(duplicate("field", &f.name, f.span, first));
            }
        }
        decls.sigs[id.index()].fields = fields;
        self.state[id.index()] = State::Done;
    }
}

/// Mark the sigs whose values can reach another value of the same sig.
/// Every reference cycle at runtime passes through one: only named types
/// can refer to themselves.
fn compute_recursive(decls: &mut Decls) {
    fn sigs_in(decls: &Decls, ty: &Ty, out: &mut Vec<SigId>) {
        match ty {
            Ty::Sig(id) => out.push(*id),
            // A union field can hold any member, so a cycle can run through
            // one without a list.
            Ty::Union(id) => out.extend(&decls.unions[id.index()].members),
            // A task holds its result.
            Ty::List(elem) | Ty::Map(_, elem) | Ty::Task(elem) => sigs_in(decls, elem, out),
            // A function value holds no data, and opaques belong to the host.
            _ => {}
        }
    }

    let edges: Vec<Vec<SigId>> = decls
        .sigs
        .iter()
        .map(|sig| {
            let mut out = Vec::new();
            for field in &sig.fields {
                sigs_in(decls, &field.ty, &mut out);
            }
            out
        })
        .collect();
    for start in 0..decls.sigs.len() {
        let mut seen = vec![false; decls.sigs.len()];
        let mut stack = edges[start].clone();
        while let Some(id) = stack.pop() {
            if id.index() == start {
                decls.sigs[start].recursive = true;
                break;
            }
            if !std::mem::replace(&mut seen[id.index()], true) {
                stack.extend(&edges[id.index()]);
            }
        }
    }
}

/// A sig can't hold itself through sig-typed fields: its default value
/// would be infinite. Lists break the chain.
fn check_containment(decls: &Decls, diags: &mut Vec<Diagnostic>) {
    fn visit(
        decls: &Decls,
        id: SigId,
        path: &mut Vec<(SigId, u32)>,
        done: &mut HashSet<SigId>,
        diags: &mut Vec<Diagnostic>,
    ) {
        if done.contains(&id) {
            return;
        }
        if let Some(pos) = path.iter().position(|(s, _)| *s == id) {
            let cycle = &path[pos..];
            let route: Vec<String> = cycle
                .iter()
                .map(|(s, f)| {
                    format!(
                        "{}.{}",
                        decls.sig(*s).name,
                        decls.sig(*s).fields[*f as usize].name
                    )
                })
                .collect();
            let (first_sig, first_field) = cycle[0];
            diags.push(
                Diagnostic::error(format!("sig `{}` contains itself", decls.sig(id).name))
                    .with_label(Label::primary(decls.sig(first_sig).fields[first_field as usize].span, ""))
                    .with_note(format!("through {}", route.join(" → ")))
                    .with_note("help: a sig field always holds a value, so this would be infinite; use a list (`[T]`) to hold zero or more"),
            );
            return;
        }
        for (i, field) in decls.sig(id).fields.iter().enumerate() {
            // An unassigned task is done, holding its type's default: as
            // much a value of that type as a field of it.
            let mut held = &field.ty;
            while let Ty::Task(value) = held {
                held = value;
            }
            if let Ty::Sig(inner) = *held {
                path.push((id, i as u32));
                visit(decls, inner, path, done, diags);
                path.pop();
            }
        }
        done.insert(id);
    }

    let mut done = HashSet::new();
    for id in 0..decls.sigs.len() {
        visit(decls, SigId(id as u32), &mut Vec::new(), &mut done, diags);
    }
}

fn compute_required(decls: &mut Decls) {
    fn required(
        decls: &Decls,
        id: SigId,
        memo: &mut HashMap<SigId, Vec<u32>>,
        visiting: &mut HashSet<SigId>,
    ) -> Vec<u32> {
        if let Some(r) = memo.get(&id) {
            return r.clone();
        }
        // A containment cycle was already reported; don't loop on it.
        if !visiting.insert(id) {
            return Vec::new();
        }
        let mut result = Vec::new();
        for (i, field) in decls.sig(id).fields.iter().enumerate() {
            let (origin, index) = field.origin;
            let has_default = decls.sig(origin).fields[index as usize]
                .default_ast
                .is_some();
            let has_zero =
                |ty: &Ty, memo: &mut HashMap<SigId, Vec<u32>>, visiting: &mut HashSet<SigId>| {
                    // An unassigned task is done, holding its type's default,
                    // so it needs one.
                    let mut ty = ty;
                    while let Ty::Task(value) = ty {
                        ty = value;
                    }
                    match ty {
                        Ty::Opaque(_) => false,
                        Ty::Sig(inner) => required(decls, *inner, memo, visiting).is_empty(),
                        // A union's default is its first member's.
                        Ty::Union(u) => decls.unions[u.index()]
                            .members
                            .first()
                            .is_some_and(|m| required(decls, *m, memo, visiting).is_empty()),
                        _ => true,
                    }
                };
            let needs_value = match &field.ty {
                // An unassigned function does nothing and returns its return
                // type's default, so it needs one.
                Ty::Func(_, ret) => !has_zero(ret, memo, visiting),
                ty => !has_zero(ty, memo, visiting),
            };
            if !has_default && needs_value {
                result.push(i as u32);
            }
        }
        visiting.remove(&id);
        memo.insert(id, result.clone());
        result
    }

    let mut memo = HashMap::new();
    for id in 0..decls.sigs.len() {
        let r = required(decls, SigId(id as u32), &mut memo, &mut HashSet::new());
        decls.sigs[id].required = r;
    }
}
