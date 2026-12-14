//! A program's types, for hosts that build forms from them: an editor
//! showing a sig's fields, or offering a union's members.

use tlang_check::decls::Decl;
use tlang_check::ty::Ty;

use crate::value::Value;
use crate::vm::Vm;

/// A field's type, as an editor needs it.
#[derive(Clone, Debug, PartialEq)]
pub enum TypeInfo {
    Int,
    Float,
    Bool,
    Str,
    /// Its name and variants, in order.
    Enum(String, Vec<String>),
    Sig(String),
    /// Its name and members, in order.
    Union(String, Vec<String>),
    List(Box<TypeInfo>),
    Map(Box<TypeInfo>, Box<TypeInfo>),
    /// Opaque values, functions and tasks: the type's name.
    Other(String),
}

/// A sig's field.
#[derive(Clone, Debug, PartialEq)]
pub struct FieldInfo {
    pub name: String,
    pub ty: TypeInfo,
    /// It has no default: construction must give it.
    pub required: bool,
}

/// A sig, its fields in order.
#[derive(Clone, Debug, PartialEq)]
pub struct SigInfo {
    pub name: String,
    pub fields: Vec<FieldInfo>,
}

impl<H> Vm<H> {
    fn type_info(&self, ty: &Ty) -> TypeInfo {
        let decls = &self.program().decls;
        match ty {
            Ty::Int => TypeInfo::Int,
            Ty::Float => TypeInfo::Float,
            Ty::Bool => TypeInfo::Bool,
            Ty::Str => TypeInfo::Str,
            Ty::Enum(id) => {
                let def = &decls.enums[id.index()];
                TypeInfo::Enum(def.name.clone(), def.variants.clone())
            }
            Ty::Sig(id) => TypeInfo::Sig(decls.sig(*id).name.clone()),
            Ty::Union(id) => {
                let def = &decls.unions[id.index()];
                let members = def.members.iter().map(|m| decls.sig(*m).name.clone());
                TypeInfo::Union(def.name.clone(), members.collect())
            }
            Ty::List(elem) => TypeInfo::List(Box::new(self.type_info(elem))),
            Ty::Map(key, value) => TypeInfo::Map(
                Box::new(self.type_info(key)),
                Box::new(self.type_info(value)),
            ),
            other => TypeInfo::Other(decls.ty_name(other)),
        }
    }

    /// A sig's fields, by its name.
    pub fn sig_info(&self, name: &str) -> Option<SigInfo> {
        let decls = &self.program().decls;
        let Some(Decl::Sig(id)) = decls.names.get(name) else {
            return None;
        };
        let def = decls.sig(*id);
        Some(SigInfo {
            name: def.name.clone(),
            fields: def
                .fields
                .iter()
                .enumerate()
                .map(|(i, f)| FieldInfo {
                    name: f.name.clone(),
                    ty: self.type_info(&f.ty),
                    required: def.required.contains(&(i as u32)),
                })
                .collect(),
        })
    }

    /// A union's members, in order, by its name.
    pub fn union_members(&self, name: &str) -> Option<Vec<String>> {
        let decls = &self.program().decls;
        let Some(Decl::Union(id)) = decls.names.get(name) else {
            return None;
        };
        let members = decls.unions[id.index()].members.iter();
        Some(members.map(|m| decls.sig(*m).name.clone()).collect())
    }

    /// The name of a sig value's sig: which member a union's value is.
    pub fn sig_name(&self, value: &Value) -> Option<&str> {
        match value {
            Value::Sig(obj) => Some(&self.program().decls.sig(obj.sig).name),
            _ => None,
        }
    }

    /// Set a field of a sig value by name, for an editor changing a value
    /// it shows. False when there's no such field. The value must have the
    /// field's type: the checker never sees this.
    pub fn set_field(&self, value: &Value, name: &str, to: Value) -> bool {
        let Value::Sig(obj) = value else {
            return false;
        };
        let Some((index, _)) = self.program().decls.sig(obj.sig).field(name) else {
            return false;
        };
        obj.fields.borrow_mut()[index as usize] = to;
        true
    }
}
