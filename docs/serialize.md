# Saving values

A host can turn a sig value into text or bytes and back. Text is for files
people read and edit: maps, animation data, save games. Bytes are for
messages between two copies of the same program: network blobs.

Both are driven by the program's types, so a value needs no annotations and
scripts don't change. The host calls them on `Vm`.

## Text

A data file holds one sig value, written as T construction:

```tl
// floor-01.tld
floor(
	name: "Mossy Steps",
	music: sound("bgm/forest.ogg"),
	stamps: [
		stamp(image: image("env/rock-03.aseprite"), pos: vec2(x: 310.0, y: 96.0)),
		stamp(image: image("env/rock-01.aseprite"), pos: vec2(x: 402.0, y: 96.0), flip: true),
	],
	doors: [door(pos: vec2(x: 1200.0, y: 64.0), lock: lock.key)],
)
```

Read and write one with:

```rust
let floor = vm.from_text(&mut host, &codecs, "floor", file, &sources)?;
let text = vm.to_text(&floor, &codecs)?;
```

`from_text` checks the text against the sig and builds the value.
`to_text` writes a value so that `from_text` gives it back.

### What a Data File Can Contain

| Kind | Written as |
|---|---|
| int, float, bool, str | a literal: `-3`, `2.5`, `1e-3`, `true`, `"a \"b\"\n"` |
| enum | its variant: `lock.key`, `ns::lock.key` |
| sig | construction with named fields: `vec2(x: 1.0, y: 2.0)` |
| list, map | a literal: `[1, 2]`, `["a": 1]`, `[:]` |
| opaque | its name and one string, read by the host's codec: `image("env/rock-03.aseprite")` |
| union | its member's construction: `door(x: 1, to: "cave.map")` |

`//` comments are allowed. Nothing else is: no names of constants, no
arithmetic, no calls to functions.

### Reading

- A field the file leaves out takes the sig's default.
- A field without a default (`docs/syntax.md` §4.3) must be in the file.
- A field the sig doesn't have is dropped, with a warning. So when a field
  is removed from a sig, old files still load.
- A value of the wrong type, an enum variant that doesn't exist, or a field
  given twice is an error.
- Every error in the file is reported at once, each with its location, like
  a script's errors.

Renaming a field loses its value in old files, as a hot reload does. Change
the name in the files too.

### Writing

The writer is deterministic, so the same value always gives the same text
and diffs show only what changed.

- Fields are written in the order the sig declares them.
- A field equal to its default is left out. When a default changes, every
  file that left the field out takes the new one.
- A value that fits in 100 columns is written on one line. A longer one puts
  each field, item or entry on its own line, indented one tab.
- Floats are written in the shortest form that reads back as the same
  number. NaN and infinity can't be written.

## Bytes

```rust
let blob: Vec<u8> = vm.encode(&slime, &codecs)?;
let slime = vm.decode(&mut host, &codecs, "slime", &blob)?;
```

The bytes hold the field values only, in declaration order: no names and no
types. So both ends must have loaded the same types. Compare
`vm.schema_hash("slime")` when two programs connect: it is equal on both ends
exactly when the bytes mean the same thing.

The hash covers the sig's name, its fields' names and types, every sig,
enum, union and opaque those types reach, each enum's variants in order,
and each union's members in order. A change to a function, or to a
default, leaves it as it was.

- Every field is written, defaults included.
- The same value always gives the same bytes, because maps keep insertion
  order. A host can compare a blob with the last one it sent and skip
  sending it when nothing changed.
- Bytes that end early, have bytes left over, or hold a value the type
  can't (an enum variant out of range, a string that isn't UTF-8) are an
  error.

The layout, for reference:

| Type | Bytes |
|---|---|
| int | zigzag LEB128 |
| float | 8 bytes, IEEE 754, little endian |
| bool | 1 byte, 0 or 1 |
| str | length (LEB128), then UTF-8 |
| enum | variant index (LEB128) |
| sig | each field, in declaration order |
| list | count (LEB128), then each item |
| map | count (LEB128), then each key and its value |
| opaque | the codec's string, as a str |
| union | the member's place in the union (LEB128), then the member |

## Opaque Values

An opaque value is the host's, so the host says how to save one. Register a
codec for each opaque type that can be saved:

```rust
let mut codecs = tlang::Codecs::<Host>::new();
codecs.add::<Image>(
	"image",
	|img| Ok(img.path.clone()),
	|host, path| host.load_image(path),
);
```

The first function turns the value into a string, the second turns the
string back into a value. Saving an opaque type without a codec is an
error naming the field.

## A Host's Own Data

A host can save its own Rust structs in the same text format, with no
scripts involved. Declare them with `#[derive(tlang::Sig)]`, build a program
from their declarations, and convert with `to_script` and `from_script`:

```rust
let mut decls = tlang::TypeDecls::default();
AnimInfo::tl_decls(&mut decls);
let script = tlang::load_source("anim.tl", &decls.source.join("\n\n"))?;
let mut runtime = script.start(tlang::Natives::<()>::new())?;

let text = runtime.vm.to_text(&runtime.vm.to_script(info), &codecs)?;
let (value, warnings) = runtime.vm.from_text(&mut (), &codecs, "anim_info", file, &sources)?;
let info: AnimInfo = runtime.vm.from_script(&value);
```

A field can name its default in tl, so a file may leave it out and text
leaves it out while it's equal:

```rust
#[derive(tlang::Sig)]
struct Stamp {
    piece: String,
    #[tl(default = 1.0)]
    scale: f64,
    #[tl(default_tl = "vec2(x: 1.0, y: 1.0)")]
    size: Vec2,
}
```

A field whose type the scripts declare, such as a union of the scripts'
own sigs, is a `tlang::Value` named by its tl type:
`#[tl(type = "[thing]")] things: Vec<tlang::Value>`. Read such data with a
program that includes the scripts. `#[derive(tlang::Union)]` on an enum
whose variants each hold one `tlang::Sig` struct declares a union from
Rust: `enum Thing { Door(Door), Slime(Slime) }` is
`union thing { door, slime }`.

`default` takes a number, bool or string, written as tl writes it.
`default_tl` takes any tl expression, as source. A field without either
defaults to its type's own default: 0, false, an empty string or list.
Keep the struct's Rust `Default` the same, since tl doesn't read it.

`load_source` compiles T held in memory. `to_script` turns a Rust value
into a script value, as a native's return value is turned, and
`from_script` turns one back.

## Building Forms From Types

An editor that shows a value's fields as widgets asks the program what its
types are, rather than knowing them itself:

```rust
let kinds = vm.union_members("thing");    // ["door", "slime"]
let slime = vm.sig_info("slime");         // fields: name, type, required
let kind = vm.sig_name(&value);           // which member a value is
vm.set_field(&value, "hp", Value::Int(7));
```

A field's type comes as a `TypeInfo`: a number, bool or string, an enum
with its variants, a sig, a union with its members, a list or map of
those, or another type by name. Adding a sig to a union in the scripts is
enough for such an editor to offer it.

## Limits

- **Values are saved as trees.** An object reached twice is an error that
  names both places, because reading it back would make two objects. Refer
  to other objects by an id instead (`target_id int`), which networking
  needs anyway.
- Function values and tasks can't be saved.
- The root must be a sig.
- A value from before a hot reload can't be saved by the new program.
- `i64::MIN` can't be written as text.
