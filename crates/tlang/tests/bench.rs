//! The benchmarks in `bench/` keep up with the language: each one loads,
//! type checks and has the `main` that `tlang bench` calls. Running them
//! is `tlang bench`'s job.

use std::path::Path;

use tlang::{Natives, Value};

#[test]
fn benchmarks_check() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../bench");
    let mut count = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        if !path.is_dir() {
            continue;
        }
        let script = tlang::load(&path).unwrap_or_else(|err| panic!("{}", err.render()));
        let mut natives = Natives::<()>::new();
        natives.add("print", |_, _| Ok(Value::Unit));
        let runtime = script
            .start(natives)
            .unwrap_or_else(|err| panic!("{}", err.render()));
        let name = path.display();
        assert!(
            runtime.vm.program().instance_of("main").is_some(),
            "{name} has no `func main()`"
        );
        let lua = path.with_extension("lua");
        assert!(lua.exists(), "{name} has no Lua twin {}", lua.display());
        count += 1;
    }
    assert!(count > 0, "no benchmarks in {}", dir.display());
}
