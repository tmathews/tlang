//! Compact S-expression dump of an AST, for golden tests and debugging.
//! Spans are left out; error golden tests cover those.

use std::fmt::Write;

use crate::ast::*;

const WIDTH: usize = 80;

enum S {
    Atom(String),
    List(Vec<S>),
}

fn atom(s: impl Into<String>) -> S {
    S::Atom(s.into())
}

macro_rules! list {
    ($($item:expr),* $(,)?) => { S::List(vec![$($item),*]) };
}

pub fn dump(file: &File) -> String {
    let mut out = String::new();
    for item in &file.items {
        write_pretty(&item_s(item), 0, &mut out);
        out.push('\n');
    }
    out
}

fn flat(s: &S) -> String {
    match s {
        S::Atom(a) => a.clone(),
        S::List(items) => format!("({})", items.iter().map(flat).collect::<Vec<_>>().join(" ")),
    }
}

/// Print on one line if it fits, otherwise the leading atoms on the first
/// line and each remaining element on its own indented line.
fn write_pretty(s: &S, indent: usize, out: &mut String) {
    let one_line = flat(s);
    let S::List(items) = s else {
        out.push_str(&one_line);
        return;
    };
    if indent + one_line.len() <= WIDTH || items.len() < 2 {
        out.push_str(&one_line);
        return;
    }
    let head = items
        .iter()
        .take_while(|i| matches!(i, S::Atom(_)))
        .count()
        .max(1);
    out.push('(');
    out.push_str(&items[..head].iter().map(flat).collect::<Vec<_>>().join(" "));
    for item in &items[head..] {
        let _ = write!(out, "\n{:width$}", "", width = indent + 2);
        write_pretty(item, indent + 2, out);
    }
    out.push(')');
}

fn item_s(item: &Item) -> S {
    match item {
        Item::Sig(sig) => {
            let mut items = vec![atom("sig"), atom(&sig.name.name)];
            for member in &sig.members {
                items.push(match member {
                    SigMember::Embed { name, .. } => list![atom("embed"), atom(&name.name)],
                    SigMember::Field(field) => {
                        let mut f = vec![
                            atom("field"),
                            atom(&field.name.name),
                            atom(type_str(&field.ty)),
                        ];
                        f.extend(field.default.as_ref().map(expr_s));
                        S::List(f)
                    }
                });
            }
            S::List(items)
        }
        Item::Enum(e) => {
            let mut items = vec![atom("enum"), atom(&e.name.name)];
            items.extend(e.variants.iter().map(|v| atom(&v.name)));
            S::List(items)
        }
        Item::Union(u) => {
            let mut items = vec![atom("union"), atom(&u.name.name)];
            items.extend(u.members.iter().map(|m| match m {
                UnionMember::Sig(name) => atom(&name.name),
                UnionMember::Embed { name, .. } => atom(format!("..{}", name.name)),
            }));
            S::List(items)
        }
        Item::Opaque(o) => list![atom("opaque"), atom(&o.name.name)],
        Item::Extern(e) => S::List(func_sig_s("extern", &e.sig)),
        Item::Func(f) => {
            let mut items = func_sig_s("func", &f.sig);
            items.push(block_s(&f.body));
            S::List(items)
        }
        Item::Const(b) => binding_s("const", b),
        Item::Test(t) => list![
            atom("test"),
            atom(format!("{:?}", t.name)),
            block_s(&t.body)
        ],
    }
}

fn func_sig_s(head: &str, sig: &FuncSig) -> Vec<S> {
    let params = sig
        .params
        .iter()
        .map(|p| list![atom(&p.name.name), atom(type_str(&p.ty))])
        .collect();
    let mut items = vec![atom(head), atom(&sig.name.name), S::List(params)];
    items.extend(sig.ret.as_ref().map(|t| atom(type_str(t))));
    items
}

fn type_str(ty: &Type) -> String {
    match ty {
        Type::Named(name) => name.name.clone(),
        Type::Bound(name, bound) => format!("{} {}", name.name, bound.name),
        Type::List(inner, _) => format!("[{}]", type_str(inner)),
        Type::Map(key, value, _) => format!("[{}: {}]", type_str(key), type_str(value)),
        Type::Task(None, _) => "task".to_string(),
        Type::Task(Some(inner), _) => format!("task {}", type_str(inner)),
        Type::Func(params, ret, _) => {
            let params: Vec<String> = params.iter().map(type_str).collect();
            let ret = ret
                .as_ref()
                .map_or(String::new(), |r| format!(" {}", type_str(r)));
            format!("func({}){ret}", params.join(", "))
        }
    }
}

fn binding_s(head: &str, b: &Binding) -> S {
    let mut items = vec![atom(head), atom(&b.name.name)];
    items.extend(b.ty.as_ref().map(|t| atom(type_str(t))));
    items.push(expr_s(&b.value));
    S::List(items)
}

fn block_s(block: &Block) -> S {
    let mut items = vec![atom("block")];
    items.extend(block.stmts.iter().map(stmt_s));
    S::List(items)
}

fn stmt_s(stmt: &Stmt) -> S {
    match &stmt.kind {
        StmtKind::Var(b) => binding_s("var", b),
        StmtKind::Const(b) => binding_s("const", b),
        StmtKind::Assign { target, op, value } => {
            list![atom(op.symbol()), expr_s(target), expr_s(value)]
        }
        StmtKind::Transfer { target, value } => list![atom("<<"), expr_s(target), expr_s(value)],
        StmtKind::If {
            branches,
            else_block,
        } => {
            let mut items = vec![atom("if")];
            for (cond, block) in branches {
                items.push(list![expr_s(cond), block_s(block)]);
            }
            if let Some(block) = else_block {
                items.push(list![atom("else"), block_s(block)]);
            }
            S::List(items)
        }
        StmtKind::For { head, body } => {
            let mut items = vec![atom("for")];
            match head {
                ForHead::Forever => {}
                ForHead::While(cond) => items.push(list![atom("while"), expr_s(cond)]),
                ForHead::Each { index, item, list } => {
                    let mut each = vec![atom("each")];
                    each.extend(index.as_ref().map(|i| atom(&i.name)));
                    each.push(atom(&item.name));
                    each.push(expr_s(list));
                    items.push(S::List(each));
                }
                ForHead::Range { var, start, end } => items.push(list![
                    atom("range"),
                    atom(&var.name),
                    expr_s(start),
                    expr_s(end)
                ]),
            }
            items.push(block_s(body));
            S::List(items)
        }
        StmtKind::Match { value, arms } => {
            let mut items = vec![atom("match"), expr_s(value)];
            for arm in arms {
                let pattern = match &arm.pattern {
                    Pattern::Wildcard(_) => atom("_"),
                    Pattern::Values(values) => S::List(values.iter().map(expr_s).collect()),
                    Pattern::Bind { member, name } => {
                        list![atom("bind"), atom(&member.name), atom(&name.name)]
                    }
                };
                items.push(list![atom("arm"), pattern, block_s(&arm.body)]);
            }
            S::List(items)
        }
        StmtKind::Return(value) => {
            let mut items = vec![atom("return")];
            items.extend(value.as_ref().map(expr_s));
            S::List(items)
        }
        StmtKind::Break => list![atom("break")],
        StmtKind::Assert(e) => list![atom("assert"), expr_s(e)],
        StmtKind::Fail(e) => list![atom("fail"), expr_s(e)],
        StmtKind::Block(body) => block_s(body),
        StmtKind::Defer(body) => list![atom("defer"), block_s(body)],
        StmtKind::Continue => list![atom("continue")],
        StmtKind::Expr(e) => expr_s(e),
    }
}

fn expr_s(expr: &Expr) -> S {
    match &expr.kind {
        ExprKind::Int(v) => atom(v.to_string()),
        ExprKind::Float(v) => atom(format!("{v:?}")),
        ExprKind::Str(v) => atom(format!("{v:?}")),
        ExprKind::Bool(v) => atom(v.to_string()),
        ExprKind::Name(n) => atom(n),
        ExprKind::List(items) => {
            let mut list = vec![atom("list")];
            list.extend(items.iter().map(expr_s));
            S::List(list)
        }
        ExprKind::Map(entries) => {
            let mut map = vec![atom("map")];
            map.extend(entries.iter().map(|(k, v)| list![expr_s(k), expr_s(v)]));
            S::List(map)
        }
        ExprKind::Unary { op, operand } => list![atom(op.symbol()), expr_s(operand)],
        ExprKind::Binary { op, lhs, rhs } => list![atom(op.symbol()), expr_s(lhs), expr_s(rhs)],
        ExprKind::Call { callee, args } => {
            let mut items = vec![atom("call"), atom(&callee.name)];
            for arg in args {
                items.push(match &arg.name {
                    Some(name) => list![atom(format!("{}:", name.name)), expr_s(&arg.value)],
                    None => expr_s(&arg.value),
                });
            }
            S::List(items)
        }
        ExprKind::CallValue { callee, args } => {
            let mut items = vec![atom("call-value"), expr_s(callee)];
            for arg in args {
                items.push(match &arg.name {
                    Some(name) => list![atom(format!("{}:", name.name)), expr_s(&arg.value)],
                    None => expr_s(&arg.value),
                });
            }
            S::List(items)
        }
        ExprKind::Field { base, name } => list![atom("."), expr_s(base), atom(&name.name)],
        ExprKind::Index { base, index } => list![atom("index"), expr_s(base), expr_s(index)],
        ExprKind::Slice { base, start, end } => {
            list![atom("slice"), expr_s(base), expr_s(start), expr_s(end)]
        }
        ExprKind::Is {
            value,
            member,
            name,
        } => {
            let mut items = vec![atom("is"), expr_s(value), atom(&member.name)];
            items.extend(name.as_ref().map(|n| atom(&n.name)));
            S::List(items)
        }
    }
}
