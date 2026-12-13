//! Reference cycles: recursive sigs are tracked, and cycles nothing else
//! holds are freed. Also that a returning function lets go of what its
//! registers held. Each script value holds a `token`, an opaque whose drop
//! the host counts. Tests run on their own threads, and the collector's
//! registry is per thread, so they don't see each other's objects.

use std::cell::Cell;
use std::rc::Rc;

use tlang_check::Program;
use tlang_syntax::{SourceMap, parse, render};
use tlang_vm::{Natives, Value, Vm, collect_cycles, tracked_sigs};

const SCRIPT: &str = r#"
opaque token
extern func new_token() token
extern func dropped() int

sig node {
    tag  token
    kids [node]
}

sig pair {
    a node
    b node
}

func make() node {
    return node(tag: new_token())
}

// A node in its own list.
func self_loop() {
    const n = make()
    n.kids << n
}

// Two nodes holding each other.
func two_loop() node {
    const a = make()
    const b = make()
    a.kids << b
    b.kids << a
    return b
}

func list_loop() [node] {
    const a = make()
    a.kids << a
    return a.kids
}

func pair_of_loops() pair {
    const a = make()
    a.kids << a
    return pair(a: a, b: two_loop())
}

sig holder {
    t token
}

func keep(t token) int {
    return 1
}

func in_a_local() int {
    const h = holder(t: new_token())
    return 2
}

func in_temporaries() int {
    return keep(new_token()) + keep(holder(t: new_token()).t)
}

// Every token is made in a callee, which has returned before `dropped`.
func freed_on_return() int {
    var n = in_a_local()
    n += in_temporaries()
    n += keep(new_token())
    return dropped() * 100 + n
}

func tree() node {
    const root = make()
    for _ in 0..3 {
        root.kids << make()
    }
    return root
}
"#;

struct Token(Rc<Cell<usize>>);

impl Drop for Token {
    fn drop(&mut self) {
        self.0.set(self.0.get() + 1);
    }
}

fn checked(source: &str) -> Program {
    let mut sources = SourceMap::default();
    let file = sources.add("cycles.tl", source.to_string());
    let (ast, mut diags) = parse(file, &sources);
    if diags.is_empty() {
        match tlang_check::check(std::slice::from_ref(&ast)) {
            Ok(program) => return program,
            Err(errors) => diags = errors,
        }
    }
    let rendered: Vec<String> = diags.iter().map(|d| render(d, &sources)).collect();
    panic!("{}", rendered.join("\n"))
}

/// The VM, and the host: the count of tokens dropped.
fn start() -> (Vm<Rc<Cell<usize>>>, Rc<Cell<usize>>) {
    start_with(SCRIPT)
}

fn start_with(script: &str) -> (Vm<Rc<Cell<usize>>>, Rc<Cell<usize>>) {
    let program = checked(script);
    let mut natives = Natives::<Rc<Cell<usize>>>::new();
    natives.add("new_token", |dropped, _| {
        Ok(Value::opaque(Token(dropped.clone())))
    });
    natives.add("dropped", |dropped, _| Ok(Value::Int(dropped.get() as i64)));
    let vm = Vm::new(program, natives).unwrap_or_else(|_| panic!());
    (vm, Rc::new(Cell::new(0)))
}

#[test]
fn only_sigs_that_reach_themselves_are_recursive() {
    let program = checked(
        "
sig vec2 {
    x float
    y float
}
sig node {
    kids [node]
}
sig a {
    bs [b]
}
sig b {
    by_name [str: a]
}
sig holder {
    n      node
    others [node]
}
sig hook {
    f func(hook)
}
sig ring {
    waits [task ring]
}
",
    );
    let recursive: Vec<(&str, bool)> = program
        .decls
        .sigs
        .iter()
        .map(|s| (s.name.as_str(), s.recursive))
        .collect();
    assert_eq!(
        recursive,
        [
            ("vec2", false),
            ("node", true),
            ("a", true),
            ("b", true),
            // Reaches nodes, but never another holder.
            ("holder", false),
            // A function value holds no data.
            ("hook", false),
            // A task holds its value.
            ("ring", true),
        ]
    );
}

#[test]
fn unreachable_cycles_are_freed() {
    let (mut vm, mut dropped) = start();
    vm.call(&mut dropped, "self_loop", Vec::new()).unwrap();
    let two = vm.call(&mut dropped, "two_loop", Vec::new()).unwrap();
    drop(two);
    // Reference counting alone frees none of them.
    assert_eq!(dropped.get(), 0);
    assert_eq!(tracked_sigs(), 3);

    assert!(collect_cycles() > 0);
    assert_eq!(dropped.get(), 3);
    assert_eq!(tracked_sigs(), 0);
}

#[test]
fn held_cycles_are_kept_whole() {
    let (mut vm, mut dropped) = start();
    let b = vm.call(&mut dropped, "two_loop", Vec::new()).unwrap();
    let list = vm.call(&mut dropped, "list_loop", Vec::new()).unwrap();
    let pair = vm.call(&mut dropped, "pair_of_loops", Vec::new()).unwrap();
    let before = [&b, &list, &pair].map(|v| vm.describe(v));

    assert_eq!(collect_cycles(), 0);
    assert_eq!(dropped.get(), 0);
    assert_eq!([&b, &list, &pair].map(|v| vm.describe(v)), before);

    // Holding one node of a cycle holds all of it; letting go frees it.
    drop(b);
    assert_eq!(collect_cycles(), 4); // two nodes and their lists
    assert_eq!(dropped.get(), 2);
    assert_eq!(collect_cycles(), 0);
    assert_eq!(dropped.get(), 2);
    drop(list);
    drop(pair);
    collect_cycles();
    assert_eq!(dropped.get(), 6);
    assert_eq!(tracked_sigs(), 0);
}

#[test]
fn returning_lets_go_of_registers() {
    let (mut vm, mut dropped) = start();
    let result = vm
        .call(&mut dropped, "freed_on_return", Vec::new())
        .unwrap();
    // Four tokens made, all four gone while `freed_on_return` still ran.
    assert_eq!(result.as_int(), 4 * 100 + 5);
    assert_eq!(dropped.get(), 4);
}

#[test]
fn trees_need_no_collection() {
    let (mut vm, mut dropped) = start();
    let root = vm.call(&mut dropped, "tree", Vec::new()).unwrap();
    assert_eq!(tracked_sigs(), 4);
    drop(root);
    assert_eq!(dropped.get(), 4);
    assert_eq!(tracked_sigs(), 0);
}

#[test]
fn collection_runs_between_calls() {
    let (mut vm, mut dropped) = start();
    for _ in 0..10_000 {
        vm.call(&mut dropped, "self_loop", Vec::new()).unwrap();
    }
    // Collected every 1024 or so, without the host asking.
    assert!(tracked_sigs() <= 1024, "{} still tracked", tracked_sigs());
    assert!(dropped.get() >= 10_000 - 1024);
}

#[test]
fn a_cycle_through_a_task_is_freed() {
    // A done task holds its value: here a ring, whose list holds the task.
    let (mut vm, mut dropped) = start_with(
        "
opaque token
extern func new_token() token

sig ring {
    tags  [token]
    waits [task ring]
}

sig maker {
    made task ring
}

func task_loop() task ring {
    const t = maker().made
    const r = get t
    r.tags << new_token()
    r.waits << t
    return t
}
",
    );
    let held = vm.call(&mut dropped, "task_loop", Vec::new()).unwrap();
    vm.call(&mut dropped, "task_loop", Vec::new()).unwrap();
    assert_eq!(dropped.get(), 0);

    // The one still held is kept whole, and can be shown.
    assert!(collect_cycles() > 0);
    assert_eq!(dropped.get(), 1);
    assert_eq!(
        vm.describe(&held),
        "task(ring(tags: [<opaque>], waits: [task(ring(...))]))"
    );
    drop(held);
    collect_cycles();
    assert_eq!(dropped.get(), 2);
    assert_eq!(tracked_sigs(), 0);
}
