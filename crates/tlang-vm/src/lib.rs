//! Compiles a checked program to register bytecode and runs it.

mod bytecode;
mod compile;
mod gc;
mod migrate;
mod native;
mod reflect;
mod serial;
mod task;
mod value;
mod vm;

pub use gc::{collect as collect_cycles, tracked as tracked_sigs};
pub use migrate::{Migration, function_seeds, migrate};
pub use native::{
    Callback, FromValue, IntoValue, NativeCx, NativeDef, SigShape, Signature, TlArgs, TlRet,
    TlType, TypeDecls, prelude_source,
};
pub use reflect::{FieldInfo, SigInfo, TypeInfo};
pub use serial::{Codecs, SerialError};
pub use task::{Completer, Task, TaskObj, TaskValue};
pub use value::{ListObj, MapData, MapKey, MapObj, SigObj, Str, Value};
pub use vm::{NativeFn, Natives, RuntimeError, Vm};
