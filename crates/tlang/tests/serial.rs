//! Saving values as text and bytes, and reading them back
//! (`docs/serialize.md`).

use tlang::{Codecs, Natives, SourceMap, Value, Vm};

/// A host image: what an `opaque image` holds.
#[derive(Clone, Debug, PartialEq)]
struct Image {
    path: String,
}

#[derive(Default)]
struct Host {
    loaded: Vec<String>,
}

fn vm(src: &str) -> Vm<Host> {
    let mut sources = SourceMap::default();
    let id = sources.add("test.tl", src.to_string());
    let (ast, diags) = tlang_syntax::parse(id, &sources);
    let render = |d: &[tlang::Diagnostic]| {
        d.iter()
            .map(|d| tlang::render(d, &sources))
            .collect::<String>()
    };
    assert!(diags.is_empty(), "\n{}", render(&diags));
    let program = tlang_check::check_seeded(std::slice::from_ref(&ast), &[])
        .unwrap_or_else(|d| panic!("\n{}", render(&d)));
    let mut natives = Natives::new();
    if src.contains("extern func image_load") {
        natives.add("image_load", |_, args| {
            Ok(Value::opaque(Image {
                path: args[0].as_str().to_string(),
            }))
        });
    }
    Vm::new(program, natives).unwrap_or_else(|d| panic!("\n{}", render(&d)))
}

fn codecs() -> Codecs<Host> {
    let mut codecs = Codecs::new();
    codecs.add::<Image>(
        "image",
        |img| Ok(img.path.clone()),
        |host: &mut Host, path| {
            if path.is_empty() {
                return Err("no path".into());
            }
            host.loaded.push(path.to_string());
            Ok(Image {
                path: path.to_string(),
            })
        },
    );
    codecs
}

/// Read `text` as a `sig`: the value and the rendered warnings, or the
/// rendered errors.
fn read(vm: &mut Vm<Host>, sig: &str, text: &str) -> Result<(Value, String), String> {
    let mut sources = SourceMap::default();
    let file = sources.add("data.tld", text.to_string());
    let render = |d: &[tlang::Diagnostic]| {
        d.iter()
            .map(|d| tlang::render(d, &sources))
            .collect::<String>()
    };
    match vm.from_text(&mut Host::default(), &codecs(), sig, file, &sources) {
        Ok((value, warnings)) => Ok((value, render(&warnings))),
        Err(errors) => Err(render(&errors)),
    }
}

fn call(vm: &mut Vm<Host>, func: &str) -> Value {
    vm.call(&mut Host::default(), func, Vec::new())
        .unwrap_or_else(|e| panic!("{}", e.message))
}

const FLOOR: &str = r#"
opaque image
extern func image_load(path str) image

enum lock { none, key, riddle }

sig vec2 {
    x float
    y float
}

sig stamp {
    image image
    pos   vec2
    flip  bool
    scale float = 1.0
}

sig door {
    pos  vec2
    lock lock
}

sig floor {
    name   str
    level  int = 1
    stamps [stamp]
    doors  [door]
    tags   [str: int]
}

func init() floor {
    const f = floor(name: "Mossy \"Steps\"\n")
    f.level = -3
    f.stamps << stamp(image: image_load("env/rock-03.aseprite"), pos: vec2(x: 310.0, y: -96.5))
    f.stamps << stamp(image: image_load("env/rock-01.aseprite"), pos: vec2(x: 402.0, y: 96.0), flip: true, scale: 0.25)
    f.doors << door(pos: vec2(x: 1200.0, y: 64.0), lock: lock.key)
    f.tags["mossy"] = 2
    f.tags["dark"] = 0
    return f
}

func small() floor {
    return floor(name: "a", doors: [door(lock: lock.riddle)])
}
"#;

#[test]
fn text_is_written_in_a_fixed_layout() {
    let mut vm = vm(FLOOR);
    let floor = call(&mut vm, "init");
    let text = vm.to_text(&floor, &codecs()).unwrap();
    assert_eq!(
        text,
        r#"floor(
	name: "Mossy \"Steps\"\n",
	level: -3,
	stamps: [
		stamp(image: image("env/rock-03.aseprite"), pos: vec2(x: 310.0, y: -96.5)),
		stamp(
			image: image("env/rock-01.aseprite"),
			pos: vec2(x: 402.0, y: 96.0),
			flip: true,
			scale: 0.25,
		),
	],
	doors: [door(pos: vec2(x: 1200.0, y: 64.0), lock: lock.key)],
	tags: ["mossy": 2, "dark": 0],
)
"#
    );
}

#[test]
fn defaults_are_left_out() {
    let mut vm = vm(FLOOR);
    let small = call(&mut vm, "small");
    let text = vm.to_text(&small, &codecs()).unwrap();
    assert_eq!(
        text,
        "floor(name: \"a\", doors: [door(lock: lock.riddle)])\n"
    );
}

#[test]
fn text_reads_back_as_the_same_value() {
    let mut vm = vm(FLOOR);
    let floor = call(&mut vm, "init");
    let text = vm.to_text(&floor, &codecs()).unwrap();
    let (back, warnings) = read(&mut vm, "floor", &text).unwrap();
    assert_eq!(warnings, "");
    assert_eq!(vm.to_text(&back, &codecs()).unwrap(), text);
    assert_eq!(vm.describe(&back), vm.describe(&floor));
}

#[test]
fn left_out_fields_take_their_defaults() {
    let mut vm = vm(FLOOR);
    let (floor, _) = read(&mut vm, "floor", "floor(name: \"x\")").unwrap();
    assert_eq!(vm.field(&floor, "level").unwrap().as_int(), 1);
    // Comments, line breaks and trailing commas are fine.
    let text = "// a floor\nfloor(\n\tname: \"x\", // its name\n\tlevel: 4,\n)\n";
    let (floor, _) = read(&mut vm, "floor", text).unwrap();
    assert_eq!(vm.field(&floor, "level").unwrap().as_int(), 4);
}

#[test]
fn an_unknown_field_is_dropped_with_a_warning() {
    let mut vm = vm(FLOOR);
    let (floor, warnings) = read(&mut vm, "floor", "floor(name: \"x\", music: 3)").unwrap();
    assert_eq!(vm.field(&floor, "name").unwrap().as_str(), "x");
    assert!(
        warnings.contains("`floor` has no field `music`"),
        "{warnings}"
    );
}

#[test]
fn every_error_is_reported_with_its_place() {
    let mut vm = vm(FLOOR);
    let text = r#"floor(
	name: 3,
	level: 1.5,
	level: 2,
	doors: [door(lock: lock.bolt), door(pos: vec2(x: 1))],
	stamps: [stamp(pos: vec2())],
	tags: [],
)"#;
    let errors = read(&mut vm, "floor", text).unwrap_err();
    for expected in [
        "expected `str`, found an int",
        "expected `float`, found an int",
        "expected `int`, found a float",
        "`level` is given twice",
        "`lock` has no variant `bolt`",
        "`stamp` needs `image`, which has no default",
        "an empty map is written `[:]`",
        "data.tld:2:",
    ] {
        assert!(
            errors.contains(expected),
            "missing {expected:?} in:\n{errors}"
        );
    }
}

#[test]
fn a_data_file_holds_only_data() {
    let mut vm = vm(FLOOR);
    let errors = read(&mut vm, "floor", "floor(name: \"a\" + \"b\")").unwrap_err();
    assert!(errors.contains("expected `str`"), "{errors}");
    let errors = read(&mut vm, "floor", "floor(name: \"a\")\nfloor()").unwrap_err();
    assert!(errors.contains("a data file holds one value"), "{errors}");
    let errors = read(&mut vm, "door", "floor(name: \"a\")").unwrap_err();
    assert!(errors.contains("expected `door`"), "{errors}");
    let errors = read(&mut vm, "nothing", "floor()").unwrap_err();
    assert!(errors.contains("no sig `nothing`"), "{errors}");
}

#[test]
fn opaque_values_go_through_their_codec() {
    let mut vm = vm(FLOOR);
    let mut host = Host::default();
    let mut sources = SourceMap::default();
    let file = sources.add(
        "data.tld",
        "stamp(image: image(\"hero.aseprite\"))".to_string(),
    );
    let (stamp, _) = vm
        .from_text(&mut host, &codecs(), "stamp", file, &sources)
        .unwrap();
    assert_eq!(host.loaded, ["hero.aseprite"]);
    let image = vm.field(&stamp, "image").unwrap();
    assert_eq!(image.as_opaque::<Image>().path, "hero.aseprite");

    let errors = read(&mut vm, "stamp", "stamp(image: image(\"\"))").unwrap_err();
    assert!(
        errors.contains("can't read this `image`: no path"),
        "{errors}"
    );

    let floor = call(&mut vm, "init");
    let error = vm.to_text(&floor, &Codecs::new()).unwrap_err();
    assert_eq!(error.at, "floor.stamps[0].image");
    assert!(error.message.contains("no codec saves `image`"), "{error}");
}

const SHARED: &str = "
sig vec2 {
    x float
    y float
}

sig pair {
    a vec2
    b vec2
    all [vec2]
}

func shared() pair {
    const p = pair()
    p.all << p.a
    return p
}

sig node {
    kids [node]
}

func cycle() node {
    const n = node()
    n.kids << n
    return n
}
";

#[test]
fn an_object_reached_twice_is_an_error() {
    let mut vm = vm(SHARED);
    let pair = call(&mut vm, "shared");
    let error = vm.to_text(&pair, &Codecs::new()).unwrap_err();
    assert_eq!(error.at, "pair.all[0]");
    assert!(
        error.message.contains("the same object as pair.a"),
        "{error}"
    );
    let error = vm.encode(&pair, &Codecs::new()).unwrap_err();
    assert_eq!(error.at, "pair.all[0]");

    let node = call(&mut vm, "cycle");
    let error = vm.encode(&node, &Codecs::new()).unwrap_err();
    assert_eq!(error.at, "node.kids[0]");
}

#[test]
fn bytes_read_back_as_the_same_value() {
    let mut vm = vm(FLOOR);
    let floor = call(&mut vm, "init");
    let bytes = vm.encode(&floor, &codecs()).unwrap();
    let back = vm
        .decode(&mut Host::default(), &codecs(), "floor", &bytes)
        .unwrap();
    assert_eq!(vm.describe(&back), vm.describe(&floor));
    // The same value gives the same bytes.
    assert_eq!(vm.encode(&back, &codecs()).unwrap(), bytes);
}

#[test]
fn ints_and_floats_keep_every_bit() {
    let src = "
sig nums {
    ints   [int]
    floats [float]
}

func init() nums {
    return nums(ints: [0, -1, 1, 9223372036854775807, -9223372036854775807 - 1],
                floats: [0.0, -0.0, 0.1, 1e300, -2.5e-300])
}
";
    let mut vm = vm(src);
    let nums = call(&mut vm, "init");
    let bytes = vm.encode(&nums, &Codecs::new()).unwrap();
    let back = vm
        .decode(&mut Host::default(), &Codecs::new(), "nums", &bytes)
        .unwrap();
    assert_eq!(vm.describe(&back), vm.describe(&nums));

    // Text can't hold the smallest int; without it, everything reads back.
    let error = vm.to_text(&nums, &Codecs::new()).unwrap_err();
    assert_eq!(error.at, "nums.ints[4]");
    let fixed = read(
        &mut vm,
        "nums",
        "nums(ints: [9223372036854775807, -5], floats: [-0.0, 0.1, 1e300, -2.5e-300, 1e-7])",
    )
    .unwrap()
    .0;
    let text = vm.to_text(&fixed, &Codecs::new()).unwrap();
    let again = read(&mut vm, "nums", &text).unwrap().0;
    assert_eq!(vm.describe(&again), vm.describe(&fixed));
    assert!(text.contains("-0.0"), "{text}");
}

#[test]
fn bad_bytes_are_an_error() {
    let mut vm = vm(FLOOR);
    let small = call(&mut vm, "small");
    let bytes = vm.encode(&small, &codecs()).unwrap();
    let mut decode = |bytes: &[u8]| {
        vm.decode(&mut Host::default(), &codecs(), "floor", bytes)
            .unwrap_err()
            .to_string()
    };
    assert!(decode(&bytes[..bytes.len() - 1]).contains("end in the middle"));
    let mut longer = bytes.clone();
    longer.push(0);
    assert!(decode(&longer).contains("1 bytes are left over"));
    // A list claiming more items than there are bytes.
    let mut huge = vec![1, b'a', 2];
    huge.extend([0xff, 0xff, 0xff, 0xff, 0x0f]);
    assert!(decode(&huge).contains("can't fit"), "{}", decode(&huge));
}

#[test]
fn a_value_from_another_program_is_refused() {
    let mut old = vm(FLOOR);
    let floor = call(&mut old, "small");
    let new = vm(FLOOR);
    let error = new.encode(&floor, &codecs()).unwrap_err();
    assert!(error.message.contains("another program"), "{error}");
}

const SCHEMA: &str = "
enum lock { none, key, riddle }

sig vec2 {
    x float
    y float
}

sig floor {
    pos   vec2
    level int = 1
    lock  lock
    tags  [str: int]
}

func small() floor {
    return floor()
}
";

#[test]
fn the_schema_hash_follows_what_the_bytes_mean() {
    let hash = |src: &str| vm(src).schema_hash("floor").unwrap();
    let base = hash(SCHEMA);
    assert_eq!(base, hash(SCHEMA));
    // Defaults and functions don't change what the bytes mean.
    assert_eq!(
        base,
        hash(&SCHEMA.replace("level int = 1", "level int = 2"))
    );
    assert_eq!(base, hash(&SCHEMA.replace("func small()", "func tiny()")));
    // Field types, field order and variant order do.
    assert_ne!(
        base,
        hash(&SCHEMA.replace("level int = 1", "level float = 1.0"))
    );
    assert_ne!(
        base,
        hash(&SCHEMA.replace("tags  [str: int]", "tags  [str: bool]"))
    );
    assert_ne!(
        base,
        hash(&SCHEMA.replace("{ none, key, riddle }", "{ none, riddle, key }"))
    );
    assert_ne!(
        base,
        hash(&SCHEMA.replace("    x float\n    y float", "    y float\n    x float"))
    );
    assert!(vm(SCHEMA).schema_hash("nothing").is_none());
}

/// A host's own data: Rust structs declared to tl by their derive, built
/// into a program of their own, saved as text and read back.
#[test]
fn host_structs_save_through_their_own_declarations() {
    #[derive(Clone, Debug, PartialEq, tlang::Sig)]
    struct Mark {
        name: String,
        frame: i64,
    }
    #[derive(Clone, Debug, PartialEq, tlang::Sig)]
    struct Sheet {
        scale: f64,
        marks: Vec<Mark>,
    }
    use tlang::TlType;
    let mut decls = tlang::TypeDecls::default();
    Sheet::tl_decls(&mut decls);
    let script = tlang::load_source("sheet.tl", &decls.source.join("\n\n"))
        .unwrap_or_else(|e| panic!("{}", e.render()));
    let mut runtime = script
        .start(Natives::<()>::new())
        .unwrap_or_else(|e| panic!("{}", e.render()));
    let vm = &mut runtime.vm;

    let sheet = Sheet {
        scale: 2.0,
        marks: vec![Mark {
            name: "step".into(),
            frame: 3,
        }],
    };
    let value = vm.to_script(sheet.clone());
    let text = vm.to_text(&value, &Codecs::new()).unwrap();
    assert_eq!(
        text,
        "sheet(scale: 2.0, marks: [mark(name: \"step\", frame: 3)])\n"
    );

    let mut sources = SourceMap::default();
    let file = sources.add("sheet.data", text);
    let (back, warnings) = vm
        .from_text(&mut (), &Codecs::new(), "sheet", file, &sources)
        .unwrap_or_else(|e| panic!("{e:?}"));
    assert!(warnings.is_empty());
    assert_eq!(vm.from_script::<Sheet>(&back), sheet);
}

/// A host struct's field can name its tl default: a file may leave it
/// out, and text leaves it out when it's equal.
#[test]
fn host_struct_fields_take_their_defaults() {
    #[derive(Clone, Debug, PartialEq, tlang::Sig)]
    struct Stamp {
        piece: String,
        #[tl(default = 1.0)]
        scale: f64,
        #[tl(default = -1)]
        layer: i64,
        #[tl(default = "full")]
        kind: String,
        #[tl(default = true)]
        shown: bool,
    }
    use tlang::TlType;
    let mut decls = tlang::TypeDecls::default();
    Stamp::tl_decls(&mut decls);
    assert_eq!(
        decls.source.join("\n"),
        "sig stamp {\n\tpiece str\n\tscale float = 1.0\n\tlayer int = -1\n\tkind  str = \"full\"\n\tshown bool = true\n}"
    );
    let script = tlang::load_source("stamp.tl", &decls.source.join("\n\n"))
        .unwrap_or_else(|e| panic!("{}", e.render()));
    let mut runtime = script
        .start(Natives::<()>::new())
        .unwrap_or_else(|e| panic!("{}", e.render()));
    let vm = &mut runtime.vm;
    let mut sources = SourceMap::default();
    let file = sources.add(
        "stamp.data",
        "stamp(piece: \"rock\", kind: \"hurt\")".to_string(),
    );
    let (value, _) = vm
        .from_text(&mut (), &Codecs::new(), "stamp", file, &sources)
        .unwrap_or_else(|e| panic!("{e:?}"));
    let stamp: Stamp = vm.from_script(&value);
    assert_eq!(
        stamp,
        Stamp {
            piece: "rock".into(),
            scale: 1.0,
            layer: -1,
            kind: "hurt".into(),
            shown: true,
        }
    );
    let text = vm.to_text(&value, &Codecs::new()).unwrap();
    assert_eq!(text, "stamp(piece: \"rock\", kind: \"hurt\")\n");
}

const THINGS: &str = r#"
sig door {
    x  int
    to str = "cave"
}

sig spawn {
    x int
}

sig slime {
    x  int
    hp int = 3
}

union thing { door, spawn, slime }

sig level {
    things [thing]
    focus  thing
}

func init() level {
    return level(things: [spawn(x: 48), door(x: 1580, to: "cave.map"), slime(x: 900, hp: 1)])
}

func first_hp(l level) int {
    match l.things[2] {
        slime s { return s.hp }
        _       { return -1 }
    }
    return 0
}
"#;

/// A list of mixed things: each written as its member's construction, and
/// read back as the same member.
#[test]
fn a_union_saves_as_its_member() {
    let mut vm = vm(THINGS);
    let level = call(&mut vm, "init");
    let text = vm.to_text(&level, &codecs()).unwrap();
    assert_eq!(
        text,
        "level(things: [spawn(x: 48), door(x: 1580, to: \"cave.map\"), slime(x: 900, hp: 1)])\n"
    );
    let (back, warnings) = read(&mut vm, "level", &text).unwrap();
    assert!(warnings.is_empty(), "{warnings}");
    assert_eq!(vm.describe(&back), vm.describe(&level));
    let hp = vm
        .call(&mut Host::default(), "first_hp", vec![back.clone()])
        .unwrap();
    assert_eq!(hp.as_int(), 1);

    // Bytes: each member's place in the union, then its fields.
    let bytes = vm.encode(&level, &codecs()).unwrap();
    let decoded = vm
        .decode(&mut Host::default(), &codecs(), "level", &bytes)
        .unwrap();
    assert_eq!(vm.describe(&decoded), vm.describe(&level));
    let mut bad = bytes.clone();
    bad[1] = 7; // the first thing's member
    let err = vm
        .decode(&mut Host::default(), &codecs(), "level", &bad)
        .unwrap_err();
    assert!(
        err.message.contains("`thing` has no member 7"),
        "{}",
        err.message
    );
}

#[test]
fn a_union_reads_only_its_members() {
    let mut vm = vm(&format!("{THINGS}\nsig rock {{\n    x int\n}}\n"));
    let err = read(&mut vm, "level", "level(things: [rock(x: 1), 3])").unwrap_err();
    assert!(err.contains("expected a `thing`, found"), "{err}");
    assert!(err.contains("one of `door`, `spawn`, `slime`"), "{err}");
    assert_eq!(err.matches("error:").count(), 2, "{err}");
}

#[test]
fn the_schema_hash_follows_a_unions_members() {
    let hash = |src: &str| vm(src).schema_hash("level").unwrap();
    let base = hash(THINGS);
    assert_ne!(
        base,
        hash(&THINGS.replace("{ door, spawn, slime }", "{ door, slime, spawn }"))
    );
    // A member's fields are part of it.
    assert_ne!(
        base,
        hash(&THINGS.replace(
            "sig spawn {\n    x int\n}",
            "sig spawn {\n    x int\n    y int\n}"
        ))
    );
    assert_eq!(base, hash(&THINGS.replace("hp int = 3", "hp int = 4")));
}

/// A Rust enum of sigs is a union: host data with mixed things.
#[test]
fn host_unions_save_as_their_member() {
    #[derive(Clone, Debug, PartialEq, tlang::Sig)]
    struct Door {
        x: i64,
        #[tl(default = "cave")]
        to: String,
    }
    #[derive(Clone, Debug, PartialEq, tlang::Sig)]
    struct Slime {
        x: i64,
    }
    #[derive(Clone, Debug, PartialEq, tlang::Union)]
    enum Thing {
        Door(Door),
        Slime(Slime),
    }
    #[derive(Clone, Debug, PartialEq, tlang::Sig)]
    struct Level {
        things: Vec<Thing>,
    }
    use tlang::TlType;
    let mut decls = tlang::TypeDecls::default();
    Level::tl_decls(&mut decls);
    let source = decls.source.join("\n\n");
    assert!(source.contains("union thing { door, slime }"), "{source}");
    let script =
        tlang::load_source("level.tl", &source).unwrap_or_else(|e| panic!("{}", e.render()));
    let mut runtime = script
        .start(Natives::<()>::new())
        .unwrap_or_else(|e| panic!("{}", e.render()));
    let vm = &mut runtime.vm;
    let level = Level {
        things: vec![
            Thing::Slime(Slime { x: 3 }),
            Thing::Door(Door {
                x: 9,
                to: "cave".into(),
            }),
        ],
    };
    let value = vm.to_script(level.clone());
    let text = vm.to_text(&value, &Codecs::new()).unwrap();
    assert_eq!(text, "level(things: [slime(x: 3), door(x: 9)])\n");
    assert_eq!(vm.from_script::<Level>(&value), level);
}

/// A host struct whose field holds the scripts' own union, and the types
/// an editor builds a form from.
#[test]
fn host_fields_take_the_scripts_types() {
    #[derive(Clone, Debug, tlang::Sig)]
    struct MapInfo {
        width: i64,
        #[tl(type = "[thing]")]
        things: Vec<Value>,
    }
    use tlang::TlType;
    let mut decls = tlang::TypeDecls::default();
    MapInfo::tl_decls(&mut decls);
    let scripts = "
enum facing { left, right }
sig door {
    x    int
    to   str
}
sig slime {
    x      int
    facing facing = facing.right
    hp     int = 3
}
union thing { door, slime }
";
    let source = format!("{scripts}\n{}", decls.source.join("\n\n"));
    let script = tlang::load_source("map.tl", &source).unwrap_or_else(|e| panic!("{}", e.render()));
    let mut runtime = script
        .start(Natives::<()>::new())
        .unwrap_or_else(|e| panic!("{}", e.render()));
    let vm = &mut runtime.vm;
    let mut sources = SourceMap::default();
    let file = sources.add(
        "a.map",
        "map_info(width: 320, things: [door(x: 1, to: \"cave\"), slime(x: 5)])".to_string(),
    );
    let (value, _) = vm
        .from_text(&mut (), &Codecs::new(), "map_info", file, &sources)
        .unwrap_or_else(|e| panic!("{e:?}"));
    let map: MapInfo = vm.from_script(&value);
    assert_eq!(map.width, 320);
    let kinds: Vec<&str> = map.things.iter().filter_map(|t| vm.sig_name(t)).collect();
    assert_eq!(kinds, ["door", "slime"]);

    // What an editor shows: the union's members, and each one's fields.
    assert_eq!(vm.union_members("thing").unwrap(), ["door", "slime"]);
    let slime = vm.sig_info("slime").unwrap();
    let fields: Vec<(&str, &tlang::TypeInfo, bool)> = slime
        .fields
        .iter()
        .map(|f| (f.name.as_str(), &f.ty, f.required))
        .collect();
    let facing = tlang::TypeInfo::Enum("facing".into(), vec!["left".into(), "right".into()]);
    assert_eq!(
        fields,
        [
            ("x", &tlang::TypeInfo::Int, false),
            ("facing", &facing, false),
            ("hp", &tlang::TypeInfo::Int, false)
        ]
    );
    // A str has a default of its own: only opaque fields and some sigs need one.
    assert!(!vm.sig_info("door").unwrap().fields[1].required);
    // An editor changes a field, and the text follows.
    assert!(vm.set_field(&map.things[1], "hp", Value::Int(7)));
    let text = vm.to_text(&value, &Codecs::new()).unwrap();
    assert_eq!(
        text,
        "map_info(width: 320, things: [door(x: 1, to: \"cave\"), slime(x: 5, hp: 7)])\n"
    );
}
