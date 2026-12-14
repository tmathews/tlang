//! Register-based bytecode. Each function has a fixed register window:
//! locals first (parameters are the first locals), then temporaries.
//! Instructions are typed, so the interpreter never checks what kind of
//! value it is adding or comparing.

use tlang_syntax::Span;

use crate::value::Str;

pub type Reg = u16;

#[derive(Clone, Copy, Debug)]
pub enum Op {
    // Loads
    Int(Reg, i64),
    Float(Reg, f64),
    Bool(Reg, bool),
    /// Index into `Module::strings`.
    Str(Reg, u32),
    Variant(Reg, u32),
    Const(Reg, u32),
    Move(Reg, Reg),

    // Arithmetic: dst, lhs, rhs
    AddI(Reg, Reg, Reg),
    SubI(Reg, Reg, Reg),
    MulI(Reg, Reg, Reg),
    DivI(Reg, Reg, Reg),
    RemI(Reg, Reg, Reg),
    AddF(Reg, Reg, Reg),
    SubF(Reg, Reg, Reg),
    MulF(Reg, Reg, Reg),
    DivF(Reg, Reg, Reg),
    Concat(Reg, Reg, Reg),
    /// dst, lhs, constant: `x + 1`, and `x - 1` as `x + -1`.
    AddIK(Reg, Reg, i32),
    NegI(Reg, Reg),
    NegF(Reg, Reg),
    Not(Reg, Reg),
    LenList(Reg, Reg),
    LenStr(Reg, Reg),

    // Comparison: dst, lhs, rhs. `>` and `>=` swap operands.
    Eq(Reg, Reg, Reg),
    Ne(Reg, Reg, Reg),
    LtI(Reg, Reg, Reg),
    LeI(Reg, Reg, Reg),
    LtF(Reg, Reg, Reg),
    LeF(Reg, Reg, Reg),
    LtS(Reg, Reg, Reg),
    LeS(Reg, Reg, Reg),

    // Conversions: dst, src
    IntToFloat(Reg, Reg),
    FloatToInt(Reg, Reg),
    EnumToInt(Reg, Reg),
    ToStr(Reg, Reg),
    /// The enum's index into `Module::enum_variants`.
    EnumToStr(Reg, Reg, u32),

    // Control flow: targets are instruction indices.
    Jump(u32),
    JumpIf(Reg, u32),
    JumpIfNot(Reg, u32),
    /// lhs, rhs, target: a comparison and `JumpIfNot` in one, for
    /// conditions. Jumps unless `lhs < rhs` (or `<=`).
    JumpUnlessLtI(Reg, Reg, u32),
    JumpUnlessLeI(Reg, Reg, u32),
    JumpUnlessLtF(Reg, Reg, u32),
    JumpUnlessLeF(Reg, Reg, u32),
    /// counter, end, target: the bottom of a counting loop. Adds 1 to the
    /// counter, then jumps back to the body while it's below `end`.
    ForLoop(Reg, Reg, u32),
    /// Arguments are in `argc` consecutive registers starting at `args`,
    /// where the callee's registers start: they become its parameters
    /// without a copy. Every register from `args` up is free in the caller.
    Call {
        dst: Reg,
        func: u32,
        args: Reg,
        argc: u16,
    },
    CallExtern {
        dst: Reg,
        ext: u32,
        args: Reg,
        argc: u16,
    },
    Return(Reg),
    ReturnUnit,
    /// dst, function: a function value.
    FuncRef(Reg, u32),
    /// Like `Call`, with the function taken from a function value and its
    /// version from the call's site table (`Module::value_sites`).
    CallValue {
        dst: Reg,
        callee: Reg,
        args: Reg,
        argc: u16,
        site: u32,
    },
    /// A runtime error with the message in the register.
    Fail(Reg),
    /// A failed `assert`: `op` indexes `ASSERT_OPS`, 0 when the condition
    /// wasn't a comparison (and `lhs`, `rhs` mean nothing).
    AssertFailed {
        lhs: Reg,
        rhs: Reg,
        op: u8,
    },

    // Sigs
    /// A new sig with every field `Unit`; init functions fill them.
    NewSig(Reg, u32, u16),
    GetField(Reg, Reg, u16),
    /// dst, value, sig: whether a union's value is that member's sig.
    IsSig(Reg, Reg, u32),
    /// `GetField` of a sig, list or map without holding it
    /// (`Value::SigRef`), for a register the following instructions only
    /// look inside: no count to raise now and lower later. The compiler
    /// uses it where nothing can take the object out of the field before
    /// the last of them (`FnCompiler::inside`).
    GetFieldRef(Reg, Reg, u16),
    /// obj, field, src
    SetField(Reg, u16, Reg),

    // Lists
    /// dst, first item register, count
    NewList(Reg, Reg, u16),
    /// dst, list, index
    Index(Reg, Reg, Reg),
    /// `Index`, as `GetFieldRef` is to `GetField`.
    IndexRef(Reg, Reg, Reg),
    /// list, index, src
    SetIndex(Reg, Reg, Reg),
    /// dst, list, start, end
    Slice(Reg, Reg, Reg, Reg),
    /// list, value
    Push(Reg, Reg),
    /// list, index, value
    Insert(Reg, Reg, Reg),
    /// dst, list, index
    Remove(Reg, Reg, Reg),
    /// list, from: moves every element of `from` onto `list`.
    Append(Reg, Reg),
    /// list, expected length: guards `for x in xs` against resizing.
    CheckLen(Reg, Reg),

    // Maps
    /// dst, first key register (key, value pairs follow), entry count
    NewMap(Reg, Reg, u16),
    /// dst, map, key: a missing key is a runtime error
    MapGet(Reg, Reg, Reg),
    /// map, key, value
    MapSet(Reg, Reg, Reg),
    /// dst, map, key: removes the entry
    MapRemove(Reg, Reg, Reg),
    /// dst, key, map
    MapHas(Reg, Reg, Reg),
    /// dst, item, list: whether the list holds an equal (`==`) element
    ListHas(Reg, Reg, Reg),
    LenMap(Reg, Reg),
    /// dst, map, position: the key or value of the n-th entry, for loops
    MapKeyAt(Reg, Reg, Reg),
    MapValueAt(Reg, Reg, Reg),
    /// map, expected length: guards `for k, v in m` against resizing.
    CheckMapLen(Reg, Reg),

    // Tasks
    /// dst, value: a task that is already done, holding the value.
    NewTask(Reg, Reg),
    /// A done task holding nothing: an unassigned bare `task`.
    NewTaskUnit(Reg),
    /// dst, task: whether it is done. Never blocks.
    TaskReady(Reg, Reg),
    /// dst, task: its value (`Unit` for a bare task), waiting for it.
    TaskGet(Reg, Reg),
}

/// Comparison operators an `assert` failure can show, by `op` code.
pub const ASSERT_OPS: [&str; 8] = ["", "==", "!=", "<", "<=", ">", ">=", "in"];

pub struct SiteTable {
    pub entries: std::collections::HashMap<u32, u32>,
    pub default: u32,
}

pub struct Function {
    pub name: String,
    pub code: Vec<Op>,
    /// Source location of each instruction, for runtime errors.
    pub spans: Vec<Span>,
    pub regs: u16,
    /// The registers that may hold a reference, which a return resets to
    /// `Unit` to let go of it. The rest only ever hold numbers, bools,
    /// enums and function values.
    pub refs: Vec<Reg>,
}

pub struct Module {
    /// Function instances first (indexed by `InstanceId`), then one init
    /// function per sig, then one per constant.
    pub functions: Vec<Function>,
    pub strings: Vec<Str>,
    pub sig_inits: Vec<u32>,
    pub const_inits: Vec<u32>,
    /// Constants in an order where each comes after those it uses.
    pub const_order: Vec<u32>,
    pub enum_variants: Vec<Vec<Str>>,
    /// The do-nothing function for each function type: an unassigned
    /// function value, returning its return type's default.
    pub default_funcs: std::collections::HashMap<tlang_check::ty::Ty, u32>,
    /// Per call through a function value: the compiled version of each
    /// function (by `FuncId`) for the types it passes, and the do-nothing
    /// function for an unassigned value.
    pub value_sites: Vec<SiteTable>,
}
