//! Host binding macros. One Rust definition per native gives its `extern`
//! declaration, the glue that converts arguments, and its registration.
//!
//! - `#[tlang::host_api(Host)]` on a module: every `pub fn` in it is a
//!   native. Generates `natives()` and `prelude()` in the module.
//! - `#[derive(tlang::Opaque)]`: a Rust type scripts hold as an `opaque`.
//! - `#[derive(tlang::Enum)]`: a fieldless Rust enum scripts see as a tl
//!   `enum`, converted by variant.
//! - `#[derive(tlang::Sig)]`: a Rust struct scripts see as a `sig`, its
//!   fields in order. Values cross as copies. A field may name its tl
//!   default: `#[tl(default = 1.0)]` for a number, bool or string, or
//!   `#[tl(default_tl = "vec2(x: 1.0)")]` for any tl expression. A
//!   `tlang::Value` field takes a type the scripts declare:
//!   `#[tl(type = "[thing]")]`.
//! - `#[derive(tlang::Union)]`: a Rust enum of one-sig variants scripts see
//!   as a `union`.
//!
//! tl names are the Rust names in snake case: `Image` is `image`, `Key::Left`
//! is `key.left`. Doc comments are copied into the prelude.

use proc_macro::TokenStream;
use proc_macro2::TokenStream as TokenStream2;
use quote::{format_ident, quote};
use syn::spanned::Spanned;
use syn::{
    Attribute, Data, DeriveInput, Fields, FnArg, Item, ItemFn, ItemMod, Pat, ReturnType, Type,
    parse_macro_input,
};

/// `ImageId` -> `image_id`.
fn snake_case(name: &str) -> String {
    let mut out = String::new();
    for (i, c) in name.chars().enumerate() {
        if c.is_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.extend(c.to_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// The text of `///` comments, one line each.
fn docs(attrs: &[Attribute]) -> String {
    attrs
        .iter()
        .filter(|a| a.path().is_ident("doc"))
        .filter_map(|a| match &a.meta {
            syn::Meta::NameValue(nv) => match &nv.value {
                syn::Expr::Lit(syn::ExprLit {
                    lit: syn::Lit::Str(s),
                    ..
                }) => Some(s.value()),
                _ => None,
            },
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// `docs` as `// ` comment lines ending in a newline, for a declaration.
fn comment(docs: &str) -> String {
    docs.lines()
        .map(|l| {
            let l = l.trim_end();
            if l.is_empty() {
                "//\n".to_string()
            } else {
                format!("//{}{l}\n", if l.starts_with(' ') { "" } else { " " })
            }
        })
        .collect()
}

#[proc_macro_derive(Opaque)]
pub fn derive_opaque(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    let ty = &input.ident;
    let name = snake_case(&ty.to_string());
    let decl = format!("{}opaque {name}", comment(&docs(&input.attrs)));
    quote! {
        impl ::tlang::TlType for #ty {
            fn tl_name() -> String {
                #name.to_string()
            }
            fn tl_decls(decls: &mut ::tlang::TypeDecls) {
                decls.add(#decl.to_string());
            }
        }
        impl ::tlang::FromValue<'_> for #ty {
            fn from_value(value: &::tlang::Value, _: &::tlang::NativeCx) -> Self {
                ::std::clone::Clone::clone(value.as_opaque::<#ty>())
            }
        }
        impl ::tlang::IntoValue for #ty {
            fn into_value(self, _: &::tlang::NativeCx) -> ::tlang::Value {
                ::tlang::Value::opaque(self)
            }
        }
    }
    .into()
}

#[proc_macro_derive(Enum)]
pub fn derive_enum(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    let ty = &input.ident;
    let Data::Enum(data) = &input.data else {
        return syn::Error::new(input.span(), "tlang::Enum needs an enum")
            .to_compile_error()
            .into();
    };
    let mut variants = Vec::new();
    for v in &data.variants {
        if !matches!(v.fields, Fields::Unit) {
            return syn::Error::new(v.span(), "tl enum variants can't hold data")
                .to_compile_error()
                .into();
        }
        variants.push(&v.ident);
    }
    let name = snake_case(&ty.to_string());
    let names: Vec<String> = variants
        .iter()
        .map(|v| snake_case(&v.to_string()))
        .collect();
    let decl = format!(
        "{}enum {name} {{ {} }}",
        comment(&docs(&input.attrs)),
        names.join(", ")
    );
    let indices: Vec<u32> = (0..variants.len() as u32).collect();
    quote! {
        impl ::tlang::TlType for #ty {
            fn tl_name() -> String {
                #name.to_string()
            }
            fn tl_decls(decls: &mut ::tlang::TypeDecls) {
                decls.add(#decl.to_string());
            }
        }
        impl ::tlang::FromValue<'_> for #ty {
            fn from_value(value: &::tlang::Value, _: &::tlang::NativeCx) -> Self {
                match value.as_enum() {
                    #(#indices => #ty::#variants,)*
                    other => panic!("no variant {} in {}", other, #name),
                }
            }
        }
        impl ::tlang::IntoValue for #ty {
            fn into_value(self, _: &::tlang::NativeCx) -> ::tlang::Value {
                ::tlang::Value::Enum(match self {
                    #(#ty::#variants => #indices,)*
                })
            }
        }
    }
    .into()
}

/// What `#[tl(...)]` says of a field: its tl default, from `default = 1.0`
/// (a literal, written as tl writes it) or `default_tl = "..."` (tl source
/// as it is); and its tl type, from `type = "[thing]"`, for a `Value` field
/// whose type the scripts declare.
#[derive(Default)]
struct FieldAttrs {
    default: Option<String>,
    ty: Option<String>,
}

fn field_attrs(field: &syn::Field) -> Result<FieldAttrs, syn::Error> {
    let mut out = FieldAttrs::default();
    let string = |value: &syn::Expr, what: &str, meta: &syn::meta::ParseNestedMeta| match value {
        syn::Expr::Lit(syn::ExprLit {
            lit: syn::Lit::Str(s),
            ..
        }) => Ok(s.value()),
        _ => Err(meta.error(format!("{what} takes tl source in a string"))),
    };
    for attr in field.attrs.iter().filter(|a| a.path().is_ident("tl")) {
        attr.parse_nested_meta(|meta| {
            let value: syn::Expr = meta.value()?.parse()?;
            if meta.path.is_ident("default") {
                out.default = Some(tl_literal(&value)?);
            } else if meta.path.is_ident("default_tl") {
                out.default = Some(string(&value, "default_tl", &meta)?);
            } else if meta.path.is_ident("type") {
                out.ty = Some(string(&value, "type", &meta)?);
            } else {
                return Err(meta.error("expected `default`, `default_tl` or `type`"));
            }
            Ok(())
        })?;
    }
    Ok(out)
}

/// A Rust literal as tl writes it: `1.0`, `-3`, `true`, `"full"`.
fn tl_literal(e: &syn::Expr) -> Result<String, syn::Error> {
    match e {
        syn::Expr::Unary(syn::ExprUnary {
            op: syn::UnOp::Neg(_),
            expr,
            ..
        }) => Ok(format!("-{}", tl_literal(expr)?)),
        syn::Expr::Lit(syn::ExprLit { lit, .. }) => match lit {
            syn::Lit::Int(i) => Ok(i.base10_digits().to_string()),
            syn::Lit::Float(f) => {
                let digits = f.base10_digits();
                Ok(if digits.contains(['.', 'e', 'E']) {
                    digits.to_string()
                } else {
                    format!("{digits}.0")
                })
            }
            syn::Lit::Bool(b) => Ok(b.value.to_string()),
            syn::Lit::Str(s) => Ok(format!("{:?}", s.value())),
            _ => Err(syn::Error::new(
                lit.span(),
                "a tl default is a number, bool or string; use default_tl for others",
            )),
        },
        _ => Err(syn::Error::new(
            e.span(),
            "a tl default is a literal; use default_tl for an expression",
        )),
    }
}

/// A Rust struct as a tl sig, its fields in order. Values cross between
/// Rust and scripts as copies. A field's `#[tl(default = ...)]` is its
/// default in tl: a file or construction may leave it out, and text leaves
/// it out when equal. Keep the Rust `Default` the same.
#[proc_macro_derive(Sig, attributes(tl))]
pub fn derive_sig(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    let ty = &input.ident;
    if !input.generics.params.is_empty() {
        return syn::Error::new(input.generics.span(), "tlang::Sig structs can't be generic")
            .to_compile_error()
            .into();
    }
    let Data::Struct(data) = &input.data else {
        return syn::Error::new(input.span(), "tlang::Sig needs a struct")
            .to_compile_error()
            .into();
    };
    let Fields::Named(fields) = &data.fields else {
        return syn::Error::new(input.span(), "tlang::Sig needs named fields")
            .to_compile_error()
            .into();
    };
    let idents: Vec<_> = fields
        .named
        .iter()
        .map(|f| f.ident.clone().expect("named"))
        .collect();
    let names: Vec<String> = idents.iter().map(|i| i.to_string()).collect();
    let indices: Vec<usize> = (0..idents.len()).collect();
    let mut defaults = Vec::new();
    // Each field's tl type, and the declarations it needs: the scripts
    // declare a `type` given by name.
    let mut tl_types = Vec::new();
    let mut tl_decls = Vec::new();
    for f in &fields.named {
        let attrs = match field_attrs(f) {
            Ok(a) => a,
            Err(e) => return e.to_compile_error().into(),
        };
        defaults.push(match attrs.default {
            Some(d) => format!(" = {d}"),
            None => String::new(),
        });
        let rust = &f.ty;
        match attrs.ty {
            Some(name) => {
                tl_types.push(quote! { #name.to_string() });
                tl_decls.push(quote! {});
            }
            None => {
                tl_types.push(quote! { <#rust as ::tlang::TlType>::tl_name() });
                tl_decls.push(quote! { <#rust as ::tlang::TlType>::tl_decls(decls); });
            }
        }
    }
    let name = snake_case(&ty.to_string());
    let header = format!("{}sig {name} {{\n", comment(&docs(&input.attrs)));
    quote! {
        impl ::tlang::TlType for #ty {
            fn tl_name() -> String {
                #name.to_string()
            }
            fn tl_decls(decls: &mut ::tlang::TypeDecls) {
                #(#tl_decls)*
                let fields = vec![#((#names.to_string(), #tl_types)),*];
                let defaults: &[&str] = &[#(#defaults),*];
                let mut source = #header.to_string();
                // Types in a column, as `tlang fmt` lines them up.
                let width = fields.iter().map(|(field, _)| field.len()).max().unwrap_or(0);
                for ((field, ty), default) in fields.iter().zip(defaults) {
                    let line = format!("{field:width$} {ty}{default}");
                    source.push_str(&format!("\t{}\n", line.trim_end()));
                }
                source.push('}');
                decls.add(source);
                decls.add_sig(::tlang::SigShape { name: #name.to_string(), fields });
            }
        }
        impl ::tlang::FromValue<'_> for #ty {
            fn from_value(value: &::tlang::Value, cx: &::tlang::NativeCx) -> Self {
                let ::tlang::Value::Sig(obj) = value else {
                    panic!(concat!("expected sig ", #name, ", found {:?}"), value)
                };
                let fields = obj.fields.borrow();
                #ty {
                    #(#idents: ::tlang::FromValue::from_value(&fields[#indices], cx),)*
                }
            }
        }
        impl ::tlang::IntoValue for #ty {
            fn into_value(self, cx: &::tlang::NativeCx) -> ::tlang::Value {
                cx.new_sig(#name, vec![#(::tlang::IntoValue::into_value(self.#idents, cx)),*])
            }
        }
    }
    .into()
}

/// A Rust enum as a tl union: each variant holds one `tlang::Sig` struct,
/// a member. `enum Thing { Door(Door), Slime(Slime) }` is
/// `union thing { door, slime }`.
#[proc_macro_derive(Union)]
pub fn derive_union(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    let ty = &input.ident;
    let Data::Enum(data) = &input.data else {
        return syn::Error::new(input.span(), "tlang::Union needs an enum")
            .to_compile_error()
            .into();
    };
    let mut variants = Vec::new();
    let mut members = Vec::new();
    for v in &data.variants {
        match &v.fields {
            Fields::Unnamed(f) if f.unnamed.len() == 1 => {
                variants.push(&v.ident);
                members.push(&f.unnamed[0].ty);
            }
            _ => {
                return syn::Error::new(
                    v.span(),
                    "each variant of a tlang::Union holds one sig: `Door(Door)`",
                )
                .to_compile_error()
                .into();
            }
        }
    }
    if variants.is_empty() {
        return syn::Error::new(input.span(), "a tlang::Union needs a variant")
            .to_compile_error()
            .into();
    }
    let name = snake_case(&ty.to_string());
    let header = format!("{}union {name} {{ ", comment(&docs(&input.attrs)));
    quote! {
        impl ::tlang::TlType for #ty {
            fn tl_name() -> String {
                #name.to_string()
            }
            fn tl_decls(decls: &mut ::tlang::TypeDecls) {
                #(<#members as ::tlang::TlType>::tl_decls(decls);)*
                let members: Vec<String> = vec![#(<#members as ::tlang::TlType>::tl_name()),*];
                decls.add(format!("{}{} }}", #header, members.join(", ")));
            }
        }
        impl ::tlang::FromValue<'_> for #ty {
            fn from_value(value: &::tlang::Value, cx: &::tlang::NativeCx) -> Self {
                let name = cx.sig_name(value).unwrap_or_default().to_string();
                #(
                    if name == <#members as ::tlang::TlType>::tl_name() {
                        return #ty::#variants(::tlang::FromValue::from_value(value, cx));
                    }
                )*
                panic!(concat!("expected a member of union ", #name, ", found {:?}"), value)
            }
        }
        impl ::tlang::IntoValue for #ty {
            fn into_value(self, cx: &::tlang::NativeCx) -> ::tlang::Value {
                match self {
                    #(#ty::#variants(member) => ::tlang::IntoValue::into_value(member, cx),)*
                }
            }
        }
    }
    .into()
}

/// A newtype naming a sig the **scripts** declare, so natives can take and
/// return it (`Callback<(Game,)>` is `func(game)`) without the host knowing
/// its fields: `#[derive(tlang::Script)] struct Game(tlang::Value);`
#[proc_macro_derive(Script)]
pub fn derive_script(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    let ty = &input.ident;
    let is_newtype = matches!(&input.data, Data::Struct(s) if matches!(&s.fields, Fields::Unnamed(f) if f.unnamed.len() == 1));
    if !is_newtype {
        return syn::Error::new(
            input.span(),
            "tlang::Script needs a newtype: `struct Game(tlang::Value);`",
        )
        .to_compile_error()
        .into();
    }
    let name = snake_case(&ty.to_string());
    quote! {
        impl ::tlang::TlType for #ty {
            fn tl_name() -> String {
                #name.to_string()
            }
        }
        impl ::tlang::FromValue<'_> for #ty {
            fn from_value(value: &::tlang::Value, _: &::tlang::NativeCx) -> Self {
                #ty(value.clone())
            }
        }
        impl ::tlang::IntoValue for #ty {
            fn into_value(self, _: &::tlang::NativeCx) -> ::tlang::Value {
                self.0
            }
        }
    }
    .into()
}

#[proc_macro_attribute]
pub fn host_api(attr: TokenStream, item: TokenStream) -> TokenStream {
    let host = parse_macro_input!(attr as Type);
    let mut module = parse_macro_input!(item as ItemMod);
    match expand_host_api(&host, &mut module) {
        Ok(tokens) => tokens.into(),
        Err(e) => e.to_compile_error().into(),
    }
}

fn expand_host_api(host: &Type, module: &mut ItemMod) -> syn::Result<TokenStream2> {
    let header = docs(&module.attrs);
    let Some((_, items)) = &mut module.content else {
        return Err(syn::Error::new(
            module.span(),
            "#[tlang::host_api] needs a module with a body: `mod api { ... }`",
        ));
    };

    let mut defs = Vec::new();
    let mut thunks = Vec::new();
    for item in items.iter() {
        let Item::Fn(f) = item else { continue };
        if !matches!(f.vis, syn::Visibility::Public(_)) {
            continue; // a private helper, not a native
        }
        let (def, thunk) = native(host, f)?;
        defs.push(def);
        thunks.push(thunk);
    }

    items.extend(thunks.into_iter().map(Item::Fn));
    let generated: syn::File = syn::parse2(quote! {
        /// Every native in this module, described for the VM and the prelude.
        pub fn defs() -> Vec<::tlang::NativeDef<#host>> {
            vec![#(#defs),*]
        }

        /// Every native in this module, ready to bind.
        pub fn natives() -> ::tlang::Natives<#host> {
            let mut natives = ::tlang::Natives::new();
            for def in defs() {
                natives.define(def);
            }
            natives
        }

        /// The tl declarations of every native in this module.
        pub fn prelude() -> String {
            ::tlang::prelude_source(#header, &defs())
        }
    })?;
    items.extend(generated.items);
    Ok(quote!(#module))
}

/// A native's `NativeDef` expression and the thunk that calls it.
fn native(host: &Type, f: &ItemFn) -> syn::Result<(TokenStream2, ItemFn)> {
    let sig = &f.sig;
    if !sig.generics.params.is_empty() {
        return Err(syn::Error::new(
            sig.generics.span(),
            "natives can't be generic",
        ));
    }
    let name = &sig.ident;
    let name_str = name.to_string();
    let thunk_name = format_ident!("__tl_native_{}", name);

    let mut inputs = sig.inputs.iter().peekable();
    // A first parameter of `&mut` type is the host.
    let takes_host = matches!(inputs.peek(), Some(FnArg::Typed(p)) if matches!(&*p.ty, Type::Reference(r) if r.mutability.is_some()));
    if takes_host {
        inputs.next();
    }

    let mut param_names = Vec::new();
    let mut param_types = Vec::new();
    for input in inputs {
        let FnArg::Typed(p) = input else {
            return Err(syn::Error::new(
                input.span(),
                "natives are free functions, not methods",
            ));
        };
        let Pat::Ident(ident) = &*p.pat else {
            return Err(syn::Error::new(
                p.pat.span(),
                "native parameters must be plain names",
            ));
        };
        param_names.push(ident.ident.to_string().trim_start_matches('_').to_string());
        param_types.push((*p.ty).clone());
    }

    // The tl return type, and how to turn the call's result into a Value.
    let call_args: Vec<_> = (0..param_types.len())
        .map(|i| format_ident!("a{i}"))
        .collect();
    let host_arg = takes_host.then(|| quote!(host,));
    let call = quote!(#name(#host_arg #(#call_args),*));
    let (ret_ty, finish): (Option<Type>, TokenStream2) = match &sig.output {
        ReturnType::Default => (None, quote! { #call; Ok(::tlang::Value::Unit) }),
        ReturnType::Type(_, ty) => match result_ok_type(ty) {
            Some(ok) if is_unit(&ok) => (
                None,
                quote! { #call.map_err(|e| e.to_string())?; Ok(::tlang::Value::Unit) },
            ),
            Some(ok) => (
                Some(ok),
                quote! { #call.map(|v| ::tlang::IntoValue::into_value(v, cx)).map_err(|e| e.to_string()) },
            ),
            None if is_unit(ty) => (None, quote! { #call; Ok(::tlang::Value::Unit) }),
            None => (
                Some((**ty).clone()),
                quote! { Ok(::tlang::IntoValue::into_value(#call, cx)) },
            ),
        },
    };

    let indices: Vec<usize> = (0..param_types.len()).collect();
    let host_param = if takes_host {
        quote!(host: &mut #host)
    } else {
        quote!(_host: &mut #host)
    };
    let thunk: ItemFn = syn::parse2(quote! {
        #[doc(hidden)]
        fn #thunk_name(#host_param, cx: &::tlang::NativeCx, args: &[::tlang::Value]) -> ::std::result::Result<::tlang::Value, String> {
            let _ = cx;
            #(let #call_args: #param_types = ::tlang::FromValue::from_value(&args[#indices], cx);)*
            #finish
        }
    })?;

    let docs = docs(&f.attrs);
    let ret = match &ret_ty {
        Some(ty) => quote!(Some(<#ty as ::tlang::TlType>::tl_name())),
        None => quote!(None),
    };
    let decl_types: Vec<&Type> = param_types.iter().chain(&ret_ty).collect();
    let def = quote! {
        ::tlang::NativeDef {
            name: #name_str,
            docs: #docs,
            params: vec![#((#param_names, <#param_types as ::tlang::TlType>::tl_name())),*],
            ret: #ret,
            types: {
                let mut types = ::tlang::TypeDecls::default();
                #(<#decl_types as ::tlang::TlType>::tl_decls(&mut types);)*
                types
            },
            call: #thunk_name,
        }
    };
    Ok((def, thunk))
}

/// `T` when `ty` is `Result<T, _>`.
fn result_ok_type(ty: &Type) -> Option<Type> {
    let Type::Path(path) = ty else { return None };
    let last = path.path.segments.last()?;
    if last.ident != "Result" {
        return None;
    }
    let syn::PathArguments::AngleBracketed(args) = &last.arguments else {
        return None;
    };
    match args.args.first()? {
        syn::GenericArgument::Type(t) => Some(t.clone()),
        _ => None,
    }
}

fn is_unit(ty: &Type) -> bool {
    matches!(ty, Type::Tuple(t) if t.elems.is_empty())
}
