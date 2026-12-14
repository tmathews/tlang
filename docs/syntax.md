# T Syntax and Semantics

T is an embedded, statically typed scripting language for Rust applications.
A host program (written in Rust) loads `.tl` files when it starts, type
checks the entire program before any of it runs, and then calls into it.

The defining feature is **structural typing on data**: a function that takes a
`body` accepts *any* value that has `body`'s fields. Types never declare what
they conform to.

Status: a first version. The rules may still change before T is stable.

---

## 1. Design Rules

These rules settle arguments. When a new feature is proposed, check it against
them first.

1. **One way of doing things.** No method-call sugar, no aliases, no optional
   alternate spellings.
2. **Operators for what the language owns, functions for everything else.**
   Values, lists and types are manipulated with operators (`#`, `<<`, `[..]`).
   Functions are either written in T or provided by the host as `extern`.
   Nothing looks like a function call but gets special treatment from the
   compiler. The one call-shaped form, `T(...)`, has a *type* in callee
   position, never a function.
3. **No hidden state.** No mutable globals, no null, no implicit conversions.
4. **The whole program is checked before it runs.** Every error the type
   checker can find is reported at load time, with locations.

---

## 2. Lexical Structure

### Source Files

A program is every `.tl` file in a script directory plus the host-generated
prelude. Files are UTF-8. Top-level names may be declared in any order.

### Namespaces

```tl
namespace ui // first line: this file's names are ui::...

func draw(b button) { // ui::draw
	::draw(b.label) // the root's draw, which ui::draw shadows
	print(b.label)  // a root name: no ui::print, so the root's
}
```

- A file without a `namespace` line is in the **root**, with the prelude.
  Types, functions and constants all share one namespace per namespace.
- A `namespace name` line must come before any declaration. Several files may
  share a namespace. Namespaces are one level deep.
- Everything is visible everywhere, written qualified: `ui::draw(b)`,
  `ui::button(label: "OK")`, `ui::align.left`, `ui::WIDTH`, and `ui::button`
  as a type. There are no imports or aliases.
- A bare name means the current namespace's own name if it has one, else the
  root's. `::name` always means the root's, for a root name the namespace
  shadows.
- Names are their qualified names everywhere else too: in error messages,
  instance lists, and hot reload, where moving a sig into a namespace
  renames it.

### Comments

```tl
// line comment, runs to end of line
```

There are no block comments.

### Identifiers

`[a-zA-Z_][a-zA-Z0-9_]*`. Convention: `snake_case` for everything, and
`SCREAMING_CASE` for top-level constants. `_` on its own is the discard name.

### Keywords

```
sig  enum  union  opaque  extern  func  var  const  test  namespace
if  else  for  in  match  is  return  break  continue  defer
assert  fail  true  false  task  ready  get
```

Type names (`int`, `float`, `bool`, `str`) are not keywords. They are
predeclared types in the prelude and cannot be redeclared.

### Literals

| Kind  | Examples | Notes |
|-------|----------|-------|
| int   | `0`, `42`, `1_000`, `0xff`, `0b1010` | 64-bit signed |
| float | `1.0`, `0.5`, `1e-3`, `2.5e10` | Must contain `.` or an exponent. `1.` and `.5` are invalid. |
| bool  | `true`, `false` | |
| str   | `"hello\n"` | One line. Escapes: `\n \t \r \\ \" \0 \u{1F600}` |
| str   | `"""` block | Raw text over several lines, below |

A `"""` block holds raw text: credits, dialogue, help screens.

```tl
const CREDITS = """
	Icicles
	  by Thomas Mathews

	No escapes here: \n is a backslash and an n.
	"""
```

- The opening `"""` ends its line; the text starts on the next.
- The block ends at a line holding only indentation and `"""`. That line's
  indentation is removed from every line of the text, so the block can be
  indented with the code around it. A line indented less is an error; blank
  lines are fine.
- The text is exactly what's written, with no escapes, and doesn't include
  the newline before the closing `"""`. `CREDITS` above is
  `"Icicles\n  by Thomas Mathews\n\nNo escapes here: \\n is a backslash and an n."`.
- `"""` inside a line is just text. Only a `"""` starting a line closes the
  block, and code can follow it: `print("""` ... `""")`.

### Indentation

Convention: tabs indent, spaces align. A line starts with one tab per block
level; anything lining up after that (a continued expression, columns of
fields or comments) is spaces, so code looks the same at any tab width.
`tlang fmt` lays files out this way, keeping their line breaks.

```tl
func overlaps(a body, b body) bool {
	return a.pos.x < b.pos.x + b.size.x && // one tab
	       b.pos.x < a.pos.x + a.size.x    // one tab, then spaces
}
```

### Statement Termination

Statements end at a newline. A line **continues** onto the next only if:

- it ends with a binary operator (`+`, `&&`, `==`, `,` …), or
- it is inside unclosed `(` or `[`.

Braces `{ }` do not cause continuation; they delimit blocks.

```tl
const ok = a.x < b.x && // continues: trailing &&
           b.y < a.y

sprite_draw(d.sprite, // continues: open paren
            d.pos.x, d.pos.y)
```

---

## 3. Types

| Type | Kind | Default value |
|------|------|---------------|
| `int` | 64-bit signed integer, value | `0` |
| `float` | 64-bit IEEE float, value | `0.0` |
| `bool` | value | `false` |
| `str` | immutable UTF-8 string, value | `""` |
| enum `E` | value | first variant |
| `[T]` | growable list, **reference** | `[]` |
| `[K: V]` | map in insertion order, **reference**; `K` is `int`, `str`, `bool` or an enum | `[:]` |
| sig `S` | record, **reference** | `S()` (see §4.3) |
| union `U` | one of several sigs, **reference** (§4.9) | its first member's default |
| opaque `O` | host-owned handle, value | none: must be supplied |
| `task T` | work whose result arrives later, **reference** (below) | a done task holding `T`'s default |

**Value** types are copied on assignment. **Reference** types are shared on
assignment: two names can refer to the same sig or list. Use `S(x)` to copy a
sig (§4.4).

### Tasks

```tl
extern func texture_load(path str) task sprite
extern func save_write(data str) task

const tex = texture_load("hero.png")
if ready tex {
	g.hero.sprite = get tex
}
```

A `task T` is work the host is doing somewhere else, which will produce a
`T`. A bare `task` produces nothing and only finishes.

- `ready t` is a `bool`: whether the task is done. It never blocks, and
  once true it stays true.
- `get t` is the task's value. It blocks until the task is done, so
  `if ready t { get t }` never blocks. It can be repeated, and gives the
  same value (for a sig or list, the same object) each time. On a bare
  `task` it is a statement: there is no value.
- Only the host makes tasks: a native returns one and finishes it later
  (§4.5). An unassigned task is done already.
- Task types match exactly, like function types, and can't use a type name
  (§5.3). Tasks compare by identity.
- A task that fails stops the scripts with a runtime error (§8).

[tasks.md](tasks.md) has the whole design, including what the host does and
what a hot reload does with a running task.

### Memory

Values are reference counted: an object is freed as soon as nothing refers
to it. References can form a cycle (a node in its own `kids` list, or two
nodes in each other's), and a cycle keeps itself alive. Those are freed by
a cycle collector instead:

- Only a **recursive** sig can be part of a cycle: one whose values can lead
  to another value of the same sig, through lists, maps and tasks
  (a `node` with a `kids [node]` field). The checker marks them; every other sig
  costs nothing extra. A sig can't hold itself through plain sig fields at
  all (§4.1), so every cycle goes through a list or map.
- The VM collects between the host's calls, once enough recursive sigs were
  made since the last time, so the work stays in proportion to the
  allocations. Trees are freed by reference counting alone, as they always
  were.
- Function values hold no data, and opaques are the host's, so neither can
  close a cycle.
- Hosts can force a collection with `tlang::collect_cycles()`, and see how
  many recursive sigs are alive with `tlang::tracked_sigs()`.

### Conversions

All conversions are explicit, using the target type in call position:

```tl
float(3)      // 3.0
int(3.9)      // 3 (truncates toward zero)
int(-3.9)     // -3
int(dir.left) // 1 (enum ordinal)
str(42)       // "42"
str(1.5)      // "1.5"
```

There is no implicit conversion between `int` and `float`, and no truthiness:
conditions must be `bool`.

---

## 4. Declarations

Only the following may appear at the top level of a file:
`sig`, `enum`, `opaque`, `extern`, `func`, `const`, `test`.

### 4.1 `sig`: Records

```tl
sig vec2 {
	x float
	y float
}

sig icicle {
	..body             // embed: every field of body is copied in here
	sprite sprite      // no default, so must be supplied at construction
	active bool        // defaults to false
	speed  float = 4.0 // explicit default (must be a constant expression)
}
```

- One field per line: `name type` or `name type = default`. There is no
  single-line form.
- Defaults follow the rules for top-level constants (§4.8), except that they
  may also construct sigs: `size vec2 = vec2(x: 1.0, y: 1.0)`. A default is
  evaluated each time a value is constructed.
- `..other` embeds the fields of sig `other` at that position. Embedding is
  textual: it creates no relationship between the two sigs. Duplicate field
  names (direct or embedded) are an error.
- A sig may not contain itself directly or indirectly through sig fields,
  because the default value would be infinite. It may contain itself inside a
  list: `children [node]`.

### 4.2 `enum`

```tl
enum dir { idle, left, right }

const d = dir.left
```

Variants are always referenced qualified (`dir.left`). Enums support `==`,
`!=`, `match` and `int(e)`.

### 4.3 Construction

A sig name in call position constructs a new value:

```tl
var a = vec2()               // all defaults
var b = vec2(x: 1.0, y: 2.0) // named fields only, any order
var h = hero(sprite: sprite_load("hero.png"))
```

- Arguments are always named. Positional construction is not allowed, except
  for the copy form below.
- Every field that has no default must be given. Opaque fields never have
  defaults.
- A field whose type is a sig defaults to that sig's default construction. If
  that sig has required fields, the outer field is required too.

### 4.4 Copy Construction

```tl
var c = rect(r)         // copy the fields rect needs from r
var d = rect(r, x: 0.0) // copy, then override x
```

`S(src, ...)` creates a new `S` and fills its fields from `src`, which must
structurally satisfy `S` (§5). Extra fields of `src` are dropped. The copy is
**shallow**: nested sig and list fields are shared with `src`. Named overrides
are applied after the copy.

### 4.5 `opaque` and `extern`

These are normally only found in the host-generated prelude.

```tl
opaque sprite // a handle owned by the host
extern func sprite_load(path str) sprite
extern func sprite_draw(s sprite, x float, y float)
extern func print(s str)
```

An `extern func` has no body. The host provides it and the type checker trusts
its signature. Opaque values support `==` and `!=` and nothing else.

Extern parameters are always matched **exactly**, never structurally. A native
function has one fixed memory layout, so it can't be instantiated per type.

Hosts don't write these declarations by hand. Each native is a Rust function
in a `#[tlang::host_api(Host)]` module; the macro generates its declaration
(with the function's doc comment), the conversion of its arguments, and its
registration. Rust types map to T types as `i64` → `int`, `f64` or
`f32` → `float` (narrowed on the way in, for graphics APIs that take `f32`),
`bool` → `bool`, `&str`/`String` → `str`; a `#[derive(tlang::Opaque)]` type
becomes an `opaque`, a fieldless `#[derive(tlang::Enum)]` enum becomes an
`enum`, and a `#[derive(tlang::Sig)]` struct becomes a `sig` with the same
fields in the same order, all named in snake case. `Vec<T>` is `[T]`.
A native returning `tlang::Task<T>` returns a `task T`, and one returning
`tlang::Task` a bare `task`: it keeps the `tlang::Completer` that comes
with it and finishes the task later, from any thread ([tasks.md](tasks.md)).

Sigs and lists cross between Rust and scripts as **copies**: a native gets
its own `Vec2`, and a script gets a new `vec2` from a native. A host sig is
an ordinary sig to scripts, so script functions match it structurally like
any other. Since types and functions share one namespace, a host sig and a
native can't share a name: `sig mouse_state` for `func mouse()`. A native
returning `Result<T, String>` is declared as returning `T`; an `Err` stops the script with a runtime error.

A native can take a script function to call later: a `tlang::Callback<(A,
B), R>` parameter is `func(a, b) r`, and the host calls it with
`Runtime::call_callback`. A callback remembers which function it is by name
and parameter types, so one stored before a hot reload calls the new code;
an unassigned function value is an unassigned callback, which does nothing.
For a callback (or any native) that passes along a sig the **scripts**
declare, the host names it with a newtype: `#[derive(tlang::Script)] struct
Game(tlang::Value);` is the scripts' `game`.

When the VM starts it compares every `extern func` with the native the host
registered, and every host sig with the Rust struct's fields, so a prelude out
of date with its host is a load error, not a crash.

### 4.6 `func`

```tl
func overlaps(a body, b body) bool {
	return a.pos.x < b.pos.x + b.size.x &&
	       b.pos.x < a.pos.x + a.size.x
}

func launch(i icicle) { // no return type: returns nothing
	i.active = true
}
```

- There is no overloading: each function name is unique.
- Parameters are bindings that cannot be reassigned, like `const`. A sig or list
  passed in can still be mutated through the parameter, because it is a
  reference.
- Bare `return` is allowed in functions with no return type.
- A function with a return type must return on every path. This is checked.
- Recursion is allowed.

### 4.7 `test`

```tl
test "icicles speed up once on screen" {
	var i = icicle(kind: 1, width: 12.0, height: 54.0)
	i.pos.y = 300.0
	fall(i)
	assert i.speed > START_SPEED
}
```

- A test is a block run by `tlang test` (or by a host), never by the game.
  Its name is a string, unique in the program.
- Tests are type checked with everything else, so a broken test is a load
  error like any other. They have no name in scope and can't be called.
- Each test runs on its own. It passes if it finishes, and fails on any
  runtime error: a failed `assert`, a `fail`, or an error in what it calls.
- `tlang test` has only `print`: a test reaching another native fails,
  saying it needs the host. A host runs its tests with its own natives
  (`Runtime::run_tests`), for example from `cargo test`.

### 4.8 `const` (Top Level)

```tl
const MAX_ICICLES = 56
const SPAWN_TIMES = [0, 15, 30, 45, 60]
```

Top-level constants must be constant expressions: literals, enum variants,
arithmetic on other constants, or lists of these. They can't call functions,
and they can only hold `int`, `float`, `bool`, `str`, enums, or lists of
those. Sigs are excluded because they are mutable references. Constants may
refer to each other in any order, but not in a cycle. Lists bound by a top-level
`const` are **frozen**. Mutating one directly through the const's name is a
compile error, and mutating it any other way (e.g. after passing it to a
function) is a runtime error.

### 4.9 `union`

```tl
union thing { door, spawn, slime }
union actor { ..thing, hero }

var t thing = door(x: 1580, to: "cave.map")
level.things << slime(x: 900)
```

A union is a closed set of sigs, its **members**. A value of the union is a
value of one of them: a list of `thing` holds doors, spawns and slimes
together.

- Members are sigs. `..other` takes in another union's members where it's
  written, as a sig's `..` takes in fields. A member listed twice, directly
  or through `..`, is an error, as is a union that takes in itself.
- A sig may be a member of any number of unions.
- A member's value is the union's wherever the union is expected: an
  annotated `var`, a field, a list or map element, an argument, a return,
  `<<`. Nothing is written to convert it. Nothing else converts: a union is
  never a member, and two unions are different types even with the same
  members.
- Structural matching (§5) doesn't see into a union: a union argument
  doesn't satisfy a sig parameter. Get the member first.
- A union's fields are never read or written through it, even ones every
  member has. Get the member with `match` (§6) or `is` (§7), so every field
  access names a sig and stays as fast as any other.
- The default is the first member's default construction, as an enum's is
  its first variant. When that member has required fields, so does a field
  of the union.
- `==` and `!=` compare references, as for sigs. A union can't be
  constructed itself (`thing()`), or used as a value.

A union's value is its member's sig reference: it takes no more memory, and
nothing but `match` and `is` looks at which member it is.

---

## 5. Structural Typing

This section is the core of the language.

### 5.1 The Rule

**Structural matching happens only at function parameters.** Everywhere else
(variable annotations, sig fields, list elements, return values) types must
match exactly.

A function parameter of sig type `S` accepts an argument of concrete sig type
`C` when, for every field `f T` in `S`:

1. `C` has a field named `f`, and
2. `C.f` has a type compatible with `T`:
   - primitive, enum, opaque: **identical**;
   - sig: `C.f`'s type satisfies `T` by this same rule (depth matching);
   - list `[U]`: `C.f` is `[V]` where `V` satisfies `U` by this same rule.

`C` may have any number of extra fields. A list parameter `[S]` accepts `[C]`
under the same rule.

```tl
sig body {
	pos  vec2
	size vec2
}

sig hero {
	pos    vec2
	size   vec2
	sprite sprite
	alive  bool
}

func fall(b body, dt float) { b.pos.y -= 9.8 * dt }

fall(the_hero, dt)   // ok: hero has pos and size; sprite and alive are ignored
```

### 5.2 Instantiation (Monomorphization)

Every function is compiled once for each distinct combination of concrete
argument types it is called with. Inside each copy, a parameter's type *is*
the concrete argument type. That is why depth matching (rule 2, sig case) is
safe to allow: anything the body does to the value is checked against the
real type.

```tl
sig pos2 {
	x float
	y float
}

sig pos3 {
	x float
	y float
	z float
}

sig drawable {
	pos    pos2
	sprite sprite
}

sig particle {
	pos    pos3
	sprite sprite
}

func nudge(d drawable) {
	d.pos.x += 1.0                    // fine for any instance
}

func reset(d drawable) {
	d.pos = pos2(x: 0.0, y: 0.0)      // fine for hero; an error for particle
}

nudge(p)   // ok
reset(p)   // error: in reset[d: particle], d.pos is pos3, and pos2 is not pos3
```

Width mismatches (a missing field, or a primitive field of the wrong type) are
always reported at the **call site** and never deferred. Only errors that
depend on what the function body does with the value come from instantiation.

### 5.3 Return Values

A function's declared return type is exact: the returned value must be exactly
that type. To return a narrower view, copy it explicitly: `return body(x)`.

To return what came in, name its type at the parameter:

```tl
func lowest(xs [T body]) T {     // T: whichever sig came in; it must satisfy body
	var best T = xs[0]
	for b in xs {
		if b.pos.y < best.pos.y {
			best = b
		}
	}
	return best
}

const i = lowest(g.icicles)      // an icicle: the one in the list, not a copy
i.active = false
```

- `T body` in a parameter's type introduces the name `T` for the sig that came
  in, which must satisfy `body`. It can sit inside a list or map
  (`[T body]`, `[str: T body]`). Each name is introduced once, in a
  parameter.
- After that, `T` can be used in later parameters, the return type, and the
  body (`var best T`). A later `b T` means "the same sig as before":
  `func swap_pos(a T body, b T)` takes two icicles or two heroes, never one of
  each.
- Each call's result has the type that came in. Each version is checked with
  `T` as that type, so `return body(x)` in `lowest` would be an error for
  icicles, reported at the call as usual (§10).
- Type names are new names: `vec2 body` is an error when `vec2` is a type.
  The bound must be a sig.
- Only functions take type names: not externs, fields, locals or function
  types. A function with type names can't be a function value (§5.4), since a
  function value has one type.

---

### 5.4 Function Values

```tl
sig tool {
	measure func(vec2) float          // a function type
	nudge   func(vec2)
}

func length(v vec2) float { ... }
func push(v vec2) { ... }

const t = tool(measure: length, nudge: push)   // functions as values
t.measure(v3)                                   // like length(v3)
t.nudge(v3)                                     // moves v3 itself
```

- A named function used as a value has type `func(T, U) R` (`R` omitted for
  no return value). There are no anonymous functions or closures: a
  callback gets its context from its parameters.
- **Calling through a value is calling the function.** Arguments match the
  value's parameter types the way they match a named function's: a `vec3`
  can go where the type says `vec2`, and the function gets the real object,
  not a copy.
- A function fits a function type when everything that type accepts, the
  function accepts too: the type's parameters satisfy the function's, and
  the return types are the same. `func shift(p point)` (just `x`) fits
  `func(vec2)`; `func depth(v vec3)` doesn't, since a `vec2` has no `z`.
- Each call through a value runs the version of the function for the types
  it passes. The checker sees every function that can reach a function type
  (stored as it, or as a type used as it) and every call through it, and
  checks each combination before anything runs. An error in one points at
  the call, where the function became a value, and the failing line.
  Reach is tracked per function type, not per field or variable: two fields
  of type `func(drawable)` share one set of functions, so a function stored
  in either must accept what calls through both pass. When that is too
  broad, give the field a type that says what it takes (`func(particle)`).
- Any expression of function type can be called: a local, a field
  (`b.on_click(g, b)`), a list element, a call's result. T still has no
  methods, so this is the only meaning of `x.f(...)`.
- A local can't share a function's name, so `f(...)` always has one
  meaning.
- **Unassigned is "do nothing":** the zero value of `func(...) R` does
  nothing and returns `R`'s default (`0`, `""`, an empty list, a default
  sig, ...). If `R` has no default (an opaque, or a sig with required
  fields), a field of that type must be given at construction.
- Function values compare by identity (`==` is "the same function").
  Constants and field defaults can't name functions.
- On hot reload, a stored function value is rebound to the new program's
  function of the same name (see the hot-reload doc).

## 6. Statements

### Variables

```tl
var x = 0         // type inferred: int
var y float = 0.0 // annotated: must match exactly
const p = vec2()  // binding cannot be reassigned; p.x can still change
```

`const` only prevents rebinding the name. It does not freeze the value it
refers to. The one exception is top-level constant lists (§4.8).

**No shadowing.** A local can't reuse the name of another local that is still
in scope, or the name of a top-level constant. Locals *may* share a name with
a type or function, as in `func hit(ball ball)`, because calls and types are
looked up separately from values.

### Assignment

```tl
x = 1
x += 1 // also -=  *=  /=  %=
p.x = 2.0
xs[0] = 5
```

Assignment is a statement, not an expression.

### Transfer: `<<`

`<<` moves the right side into the left side. It is a statement.

```tl
xs << v             // push v onto the end of xs
ev << xs[0]         // remove xs[0] from xs and store it in ev
last << xs[#xs - 1] // pop the last element
xs[2] << v          // insert v before index 2
xs << ys            // append every element of ys to xs; ys becomes empty
```

The rule: **an index expression on the right removes that element; an index
expression on the left inserts at that position.** The operand types
(element vs list) select between pushing one element and appending a list.

On maps, `v << m[k]` removes the key and stores its value in `v` (a missing
key is a runtime error). Maps have no positions, so `m[k] << v` is an error:
set a key with `m[k] = v`.
`<<` is never a bit shift. _(Bitwise operators: later, with distinct spellings.)_

### `if`

```tl
if a < b {
	...
} else if a == b {
	...
} else {
	...
}
```

Conditions must be `bool` and need no parentheses. Braces are required.

### `for`

```tl
for {}            // forever (until break/return)
for cond {}       // while
for i in 0..10 {} // range: 0 to 9
for x in xs {}    // each element
for i, x in xs {} // index and element
for k, v in m {}  // key and value of a map, in insertion order
```

- `a..b` is half-open (excludes `b`). Ranges only appear in `for` and slices.
- When iterating a list of sigs, `x` refers to each element, so mutating
  `x.field` changes the list's element. For value types, `x` is a copy.
- A loop over a map always names both the key and the value.
- Changing a list's length or a map's size while iterating over it is a
  runtime error.
- `break` and `continue` apply to the innermost loop.

### `match`

```tl
match g.hero.facing {
	dir.left  { g.hero.pos.x -= 3.0 }
	dir.right { g.hero.pos.x += 3.0 }
	dir.idle  {}
}

match n {
	0, 1 { print("small") }
	_    { print("big") }
}
```

- Works on enums, `int`, `str` and unions.
- Patterns are enum variants (`dir.left`) or literals (`0`, `-1`, `"a"`).
  A value may appear in only one arm.
- A `_` arm must come last.
- On enums, every variant must be covered, unless a `_` arm is present.
- On `int` and `str`, a `_` arm is required.
- Arms are tried in order and there is no fallthrough.

On a union, the arms are its members by name. An arm with one member may
name the value, as that member, for its block:

```tl
match t {
	door d       { go(d.to) }
	slime s      { s.hp -= 1 }
	spawn, decor {}
}
```

- Every member must be covered, unless a `_` arm is present.
- The name is a constant of the member's type: the same object as `t`,
  whose fields can change.

### `assert`, `fail`

```tl
assert i.speed > START_SPEED // error: assertion failed: 4.0 > 4.0
fail "zero has no sign"      // error: zero has no sign
```

`assert` takes a `bool` and stops the script with a runtime error if it's
false; when the condition is a comparison, the error shows both sides.
`fail` takes a `str` and stops the script with it as the error. Both work in
any function, so checks can live in helpers that tests share, and in a game
they are runtime errors like a division by zero. `fail` leaves the function,
so a function that must return a value can end with one.

### Blocks

```tl
{
	var tmp = load(path)
	defer free(tmp)
	use(tmp)
} // tmp ends here, and free(tmp) runs
```

A `{ ... }` on its own is a nested scope. Names declared in it end with it,
so the same name can be declared again after it, and its `defer`s run as it
exits. A `{` at the start of a statement always opens a block, since no
expression starts with `{`.

### `return`, `break`, `continue`

As usual. `return` takes an expression only if the function has a return type.

### `defer`

```tl
func draw_panel(p panel) {
	push_clip(p.rect)
	defer pop_clip() // runs however draw_panel's block exits
	if p.hidden {
		return // pop_clip() runs here
	}
	for item in p.items {
		push_transform(item.pos)
		defer pop_transform() // runs at the end of every pass
		if item.skip {
			continue // and here
		}
		draw_item(item)
	}
} // and here
```

`defer` sets code aside to run when the enclosing **block** exits: at its
end, or at a `return`, `break` or `continue` that leaves it. It's how paired
calls stay paired without closures.

- **One assignment, `<<` or call**, or a **block**: `defer { a()  b() }`.
  Anything else (`if`, `for`, `var`, ...) goes in a block.
- **Last in, first out.** Several `defer`s in a block run newest first, and
  an exit leaving several blocks runs the innermost block's first.
- **Only exits after it.** A `return` before the `defer` line doesn't run it.
- **Evaluated at exit.** It's code that runs later: `defer print(str(n))`
  prints `n` as it is when the block exits. To use a value from the moment
  of the `defer`, put it in a `const` first:

  ```tl
  const saved = g.alpha
  g.alpha = 0.5
  defer g.alpha = saved          // the alpha from before
  ```

  Sigs and lists are references, so `const saved = g.pos` shares the
  position. Copy it to keep the old value: `const saved = vec2(g.pos)`.
- **Names resolve where the `defer` is written,** so it can only use names
  declared above it.
- **A `return` value is worked out first.** In `return count(p)`, `count` runs
  before the deferred code does.
- **Deferred code can't jump out:** `return` inside it is an error, and so are
  `break` and `continue` unless their loop is inside the deferred code too.
- **A runtime error doesn't run it.** The host's call is abandoned with the
  error, deferred code and all. Hosts whose natives keep stacks (clip rects,
  transforms) should reset them at the start of each frame.

There is no runtime cost: the compiler places a copy of the deferred code at
each exit, as if written there by hand. Errors in it point at the `defer`
line.

---

## 7. Expressions

### Operators by Precedence (Highest First)

| Level | Operators | Associativity |
|-------|-----------|---------------|
| 1 | `f(..)` `T(..)` `x.f` `xs[i]` `xs[a..b]` | left (postfix) |
| 2 | `-x` `!x` `#x` `ready t` `get t` | prefix |
| 3 | `*` `/` `%` | left |
| 4 | `+` `-` | left |
| 5 | `==` `!=` `<` `<=` `>` `>=` `in` `is` | **none**: `a < b < c` is an error |
| 6 | `&&` | left |
| 7 | `\|\|` | left |

`..` is not an operator. It is part of `for` range syntax and slice syntax.

### `is`

```tl
if t is door d {
	go(d.to)
} else if t is slime {
	print("a slime")
}
const dangerous = t is slime || t is bat
```

`v is m` is a `bool`: whether the union value `v` is its member `m`. As an
`if` or `else if`'s whole condition it may name the value, as that member,
for that branch's block: `v is m n`. Anywhere else, `is` takes no name.

### Operator Types

| Operator | Operands | Result |
|----------|----------|--------|
| `+ - * /` | `int, int` or `float, float` | same type |
| `%` | `int, int` | `int` |
| `+` | `str, str` | `str` (concatenation) |
| `== !=` | any two values of the same type (sigs and lists compare by reference) | `bool` |
| `< <= > >=` | `int`, `float` or `str` (lexicographic) | `bool` |
| `&& \|\|` | `bool` (short-circuit) | `bool` |
| `!` | `bool` | `bool` |
| `-` (unary) | `int` or `float` | same |
| `#` | `[T]` (element count), `[K: V]` (entries) or `str` (byte length) | `int` |
| `xs[i]` | `[T]`, `int` | `T` |
| `m[k]` | `[K: V]`, `K` | `V`; a missing key is a runtime error |
| `in` | `K in [K: V]` (has the key) or `T in [T]` (has an `==` element) | `bool` |
| `xs[a..b]` | `[T]`, `int`, `int` | new `[T]` (shallow copy) |
| `ready` | `task T` or `task` | `bool`; never blocks |
| `get` | `task T` | `T`; blocks until the task is done |

Integer `/` truncates toward zero. Integer division by zero, an out-of-bounds
index and an invalid slice are runtime errors.

### List and Map Literals

```tl
var xs = [1, 2, 3]       // [int]
var ys [vec2] = []       // an empty literal needs a known element type
var m = ["a": 1, "b": 2] // [str: int]
var n [str: int] = [:]   // the empty map
```

A literal is a map when its first element is `key: value`, and then every
element must be. Setting `m[k] = v` adds the key or replaces its value in
place; maps keep insertion order, so loops and hot reload are predictable.

---

## 8. Runtime Errors

Runtime errors (index out of bounds, division by zero, mutating a frozen list,
changing a list's length during iteration) stop the script and return an error
to the host with a T stack trace. The host decides what happens next. A
typical host stops calling the scripts, shows the error, and carries on once
a hot reload fixes it, with the state as the failing call left it.

A task the host fails is a runtime error too: in the script that is looking
at it with `ready` or `get`, or else on the host's next call. Whatever the
error, every task that wasn't done is then cancelled, and `get` on a
cancelled task is itself a runtime error ([tasks.md](tasks.md)).

---

## 9. Host Entry Points

The host, not the script, owns the main loop. A host declares which functions
it expects: an `init` that returns the state, and calls that take the state
first, then any arguments the host declares, by type. A typical game uses:

```tl
func init() game
func update(g game, dt float)
```

The host checks for these at load time, and a missing or mismatched entry
point is a load error like any other.

---

## 10. Error Reporting

Every error has a primary location, labels written in terms of the user's
concrete types, and a `help` line where a likely fix exists.

### Width Errors: At the Call Site

```
error: `particle` does not satisfy `body`
  --> fx.tl:40:10
   |
40 |     fall(p, dt)
   |          ^ `particle` is missing field `size vec2`
   |
note: `fall` expects `b body`
  --> physics.tl:3:11
```

### Instantiation Errors: Still at the Call Site

Errors found while checking an instance (§5.2) are reported **at the call site
where the concrete type entered**, followed by the line in the body that
caused them. The checker treats each function body as a list of requirements
it places on its parameters (e.g. "`d.pos` must accept a `pos2`"), so the
error can say which requirement failed, where it comes from, and which field
of the user's type breaks it:

```
error: `particle` can't be passed to `reset`
  --> fx.tl:41:11
   |
41 |     reset(p)
   |           ^ `p` is `particle`
   |
  ::: render.tl:12:5
   |
12 |     d.pos = pos2(x: 0.0, y: 0.0)
   |     ^^^^^ `reset` assigns a `pos2` to `d.pos`, but `particle.pos` is `pos3`
   |
   = help: either give `particle.pos` the type `pos2`, or change `reset` to
           assign the fields (`d.pos.x = 0.0`) instead of replacing `d.pos`
```

When the failing requirement comes from a deeper call, the chain is printed
outermost first, one frame per line, ending at the offending operation:

```
   = via: reset(p)              fx.tl:41
          → clear(d.pos)        render.tl:13
          → v = pos2(...)       math.tl:7
```

Each failing requirement is reported **once**, even if several call sites
trigger it. Additional call sites are listed in a `note` ("also reached from 2
other calls: …").

Tooling: `tlang check --instances <func>` lists every instance of a function
with its concrete parameter types and the call sites that created it.

---

## 11. Grammar (EBNF)

```ebnf
program     = [ "namespace" IDENT NL ] { item } ;
item        = sig_decl | enum_decl | union_decl | opaque_decl | extern_decl
            | func_decl | const_decl | test_decl ;

sig_decl    = "sig" IDENT "{" NL { sig_member NL } "}" ;
sig_member  = ".." IDENT
            | IDENT type [ "=" expr ] ;
enum_decl   = "enum" IDENT "{" IDENT { "," IDENT } [ "," ] "}" ;
union_decl  = "union" IDENT "{" member { "," member } [ "," ] "}" ;
member      = [ ".." ] name ;
opaque_decl = "opaque" IDENT ;
extern_decl = "extern" "func" IDENT params [ type ] ;
func_decl   = "func" IDENT params [ type ] block ;
const_decl  = "const" IDENT [ type ] "=" expr ;
test_decl   = "test" STRING block ;

params      = "(" [ param { "," param } [ "," ] ] ")" ;
param       = IDENT param_type ;
param_type  = IDENT name                           (* T body: names the sig *)
            | "[" [ type ":" ] param_type "]"
            | type ;
type        = name
            | "[" type "]" | "[" type ":" type "]"
            | "func" "(" [ type { "," type } ] ")" [ type ]
            | "task" [ type ] ;
name        = [ [ IDENT ] "::" ] IDENT ;           (* ui::button, ::draw *)

block       = "{" [ NL ] [ stmt { NL stmt } [ NL ] ] "}" ;
stmt        = "var" IDENT [ type ] "=" expr
            | "const" IDENT [ type ] "=" expr
            | place assign_op expr
            | place "<<" expr
            | "if" expr block { "else" "if" expr block } [ "else" block ]
            | "for" [ for_head ] block
            | "match" expr "{" { match_arm } "}"
            | "return" [ expr ]
            | "break" | "continue"
            | "assert" expr | "fail" expr
            | "defer" ( block | deferrable )
            | block
            | expr ;
deferrable  = place assign_op expr | place "<<" expr | expr ;
assign_op   = "=" | "+=" | "-=" | "*=" | "/=" | "%=" ;
place       = IDENT { "." IDENT | "[" expr "]" } ;
for_head    = expr                                 (* while *)
            | IDENT [ "," IDENT ] "in" iterable ;
iterable    = expr | expr ".." expr ;
match_arm   = ( "_" | name IDENT | expr { "," expr } ) block ;

expr        = (* precedence climbing per §7 *) ;
unary       = ( "-" | "!" | "#" | "ready" | "get" ) unary | postfix ;
is_test     = unary "is" name [ IDENT ] ;          (* the name only in an if *)
primary     = INT | FLOAT | STR | "true" | "false"
            | IDENT
            | "(" expr ")"
            | "[" [ expr { "," expr } [ "," ] ] "]" ;
postfix     = primary { "(" args ")" | "." IDENT | "[" expr [ ".." expr ] "]" } ;
args        = [ arg { "," arg } [ "," ] ] ;
arg         = [ IDENT ":" ] expr ;
```

Notes:

- In a call `f(args)`, named `IDENT:` arguments are only valid when `f` is a
  sig (construction). Function calls take positional arguments only.
- An expression is a statement only when it is a call or a `get`.
- In `if`, `for` and `match` heads, a `{` always opens the block, so no
  expression can start with `{`. That is why construction uses `S(...)`, and it
  removes the `if x == point{` ambiguity found in Go and Rust.

---

## 12. Left Out on Purpose

- **Closures** (anonymous functions capturing locals) are deliberately left
  out (§5.4): they have no name to show in errors or to rebind on reload.

---

## Appendix: Complete Example

```tl
enum dir { idle, left, right }

sig vec2 {
	x float
	y float
}

sig body {
	pos  vec2
	size vec2
}

sig drawable {
	pos    vec2
	sprite sprite
}

sig icicle {
	..body
	sprite sprite
	active bool
	speed  float = 4.0
	accel  float = 1.025
}

sig hero {
	..body
	sprite sprite
	alive  bool = true
	facing dir
}

sig game {
	hero    hero
	icicles [icicle]
	fallen  int
	elapsed float
}

const MAX_ICICLES = 56

func overlaps(a body, b body) bool {
	return a.pos.x < b.pos.x + b.size.x &&
	       b.pos.x < a.pos.x + a.size.x &&
	       a.pos.y < b.pos.y + b.size.y &&
	       b.pos.y < a.pos.y + a.size.y
}

func draw(d drawable) {
	sprite_draw(d.sprite, d.pos.x, d.pos.y)
}

func launch(i icicle) {
	i.active = true
	i.speed = 4.0
	i.pos = vec2(x: rand_float(0.0, 480.0), y: 380.0)
}

func fall(i icicle, dt float) {
	i.speed *= i.accel
	i.pos.y -= i.speed * dt
}

func init() game {
	var g = game(hero: hero(sprite: sprite_load("hero.png")))
	for _ in 0..MAX_ICICLES {
		g.icicles << icicle(sprite: sprite_load("icicle.png"))
	}
	return g
}

func update(g game, dt float) {
	g.elapsed += dt

	match g.hero.facing {
		dir.left  { g.hero.pos.x -= 3.0 }
		dir.right { g.hero.pos.x += 3.0 }
		dir.idle  {}
	}

	for i in g.icicles {
		if !i.active {
			continue
		}
		fall(i, dt)
		if i.pos.y < 20.0 {
			g.fallen += 1
			i.active = false
		} else if g.hero.alive && overlaps(i, g.hero) {
			g.hero.alive = false
		}
		draw(i)
	}
	draw(g.hero)
}
```
