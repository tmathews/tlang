# A Guide to T

This is a walk through the language from the first line to a host's main
loop, meant to be read top to bottom. For the exact rules, the grammar and
the corner cases, see the reference: [syntax.md](syntax.md).

The examples build on each other and borrow from Icicles, a game where a
hero dodges falling icicles. T isn't only for games; one just makes for
examples that are easy to picture.

## A First Program

A T program is a directory of `.tl` files. They are loaded together,
and top-level names can be used from any file, in any order. Put this in
`hello/main.tl`:

```tl
extern func print(s str)

func main() {
	var lives = 3          // an int, inferred
	var speed float = 4.0  // or say the type
	const name = "icicles" // a const can't be reassigned

	lives -= 1
	speed *= 1.5
	print(name + ": " + str(lives) + " lives at speed " + str(speed))
}
```

```sh
tlang run hello    # icicles: 2 lives at speed 6.0
```

A few things are already on show:

- Statements end at the end of the line. There are no semicolons.
- `print` isn't built in. `extern func` declares a function the host
  provides, and `tlang run` provides exactly that one. In a host these
  declarations are generated from its Rust code
  ([Talking to the Host](#talking-to-the-host)).
- The basic types are `int`, `float`, `bool` and `str`. Nothing converts on
  its own: `lives * speed` is an error, and `float(lives) * speed` is how to
  write it. `str(x)`, `int(x)` and `float(x)` are the conversions.
- There is no null. Every type has a default value (`0`, `0.0`, `false`,
  `""`), and every variable holds a value of its type.

The whole program is type checked before `main` is called. `tlang check
hello` does only the checking, and reports every error it finds rather than
stopping at the first.

Constants can also sit at the top level, where the whole program sees them.
By convention they are in capitals:

```tl
const MAX_ICICLES = 56
const START_SPEED = 4.0
const SPAWN_TIMES = [0, 15, 30, 45, 60]
```

There are no global variables. State lives in values that are passed
around, which is what makes hot reload possible later.

## Sigs

A `sig` is a record: named fields, each with a type.

```tl
sig vec2 {
	x float
	y float
}

sig icicle {
	pos    vec2
	size   vec2 = vec2(x: 8.0, y: 32.0)
	speed  float = START_SPEED
	active bool
}
```

A field can have a default. One without gets its type's default, so `pos`
starts at `vec2()`, which is `0.0, 0.0`, and `active` starts `false`. That
means a sig can always be made with no arguments at all:

```tl
func make_icicles() [icicle] {
	const a = icicle()                         // all defaults
	const b = icicle(speed: 6.0, active: true) // named fields, in any order
	const c = b                                // the same icicle as b
	const d = icicle(b, speed: 1.0)            // a copy of b, with one change

	c.speed = 9.0 // b.speed is 9.0 too; d.speed is still 1.0
	return [a, b, c, d]
}
```

Two things to notice here.

Sigs are **references**. `c = b` gives the same icicle a second name, and a
function that is passed an icicle can change it. Numbers, bools, strings and
enums are values and are copied. (`const` stops a name being reassigned. It
doesn't freeze what the name refers to.)

To get a separate value, **copy** it: `icicle(b)` makes a new icicle with
`b`'s fields, and any named arguments after it override them. The copy is
one level deep, so `d.pos` is still the same `vec2` as `b.pos` until it
gets its own with `icicle(b, pos: vec2(b.pos))`.

## Enums and `match`

```tl
enum dir { idle, left, right }

func step(pos vec2, facing dir) {
	match facing {
		dir.left  { pos.x -= 3.0 }
		dir.right { pos.x += 3.0 }
		dir.idle  {}
	}
}
```

Variants are always written with their enum, `dir.left`. A `match` on an
enum has to cover every variant, so adding one to `dir` turns every `match`
that forgot it into an error at load. An enum's default is its first
variant.

`match` also works on `int` and `str`, where it needs a `_` arm for
everything else:

```tl
func describe(lives int) str {
	match lives {
		0    { return "game over" }
		1, 2 { return "careful" }
		_    { return "fine" }
	}
}
```

## Structural Typing

This is the part that makes T what it is. Here are three sigs:

```tl
sig body {
	pos  vec2
	size vec2
}

sig hero {
	pos    vec2
	size   vec2 = vec2(x: 16.0, y: 24.0)
	facing dir
	lives  int = 3
}

func overlaps(a body, b body) bool {
	return a.pos.x < b.pos.x + b.size.x &&
	       b.pos.x < a.pos.x + a.size.x &&
	       a.pos.y < b.pos.y + b.size.y &&
	       b.pos.y < a.pos.y + a.size.y
}

func hit(h hero, i icicle) bool {
	return overlaps(h, i)
}
```

`overlaps` takes two bodies, and `hit` gives it a hero and an icicle.
Neither sig says anything about `body`. They have a `pos vec2` and a `size
vec2`, and that is all a `body` parameter asks for. Extra fields are
ignored.

There is nothing to declare and nothing to implement. Write the function in
terms of the fields it needs, and it works on everything that has them,
including sigs written later.

It is still fully checked. Pass something without the fields and the
program doesn't load:

```
error: `vec2` does not satisfy `body`
  --> hello/main.tl:66:21
   |
28 | func overlaps(a body, b body) bool {
   |                         ---- `overlaps` expects `b body`
  ...
66 |     assert overlaps(h, vec2())
   |                        ^^^^^^ `vec2` is missing field `pos vec2`
```

The function gets the real object, not a cut-down copy, so changes it makes
are changes to the hero:

```tl
func fall(b body, dt float) { b.pos.y -= 9.8 * dt }
```

### Only at Parameters

The loose matching happens when calling a function, and nowhere else. A
variable, a field, a list element and a return value all have exactly the
type they say. To hold a hero as a `body`, copy the fields across:

```tl
func shadow_of(h hero) body {
	return body(h) // a new body with the hero's pos and size
}
```

### Getting the Same Type Back

A function that takes a `body` and returns one has to return exactly a
`body`, which loses the icicle that went in. Giving the type a name at the
parameter keeps it:

```tl
func lowest(xs [T body]) T { // T: whichever sig came in, as long as it's a body
	var best T = xs[0]
	for b in xs {
		if b.pos.y < best.pos.y {
			best = b
		}
	}
	return best
}

func stop_lowest(icicles [icicle]) {
	const i = lowest(icicles) // an icicle, not just a body
	i.speed = 0.0
}
```

### How It Works

The checker makes a separate version of a function for each combination of
types it is called with, and checks each one against the real types. So
there is no cost at run time for the flexibility: inside `overlaps(h, i)`,
`a` simply is a hero. `tlang check --instances` lists the versions it made.

## Embedding

Writing `pos` and `size` into every sig that should be a body gets old.
`..body` copies them in:

```tl
sig orc {
	..body // every field of body, copied in here
	health int = 10
}
```

It saves typing and nothing more. There is no inheritance and no
relationship between the two sigs: an `orc` is a body because of the fields
it ends up with, exactly as if they had been typed out.

## Unions

A list holds one type. A union lets that type be one of several sigs, so a
level's doors, spawns and slimes go in one list:

```tl
sig door {
	x  int
	to str
}

sig slime {
	x  int
	hp int = 3
}

union thing { door, slime }

sig level {
	things [thing]
}

const l = level(things: [door(x: 1580, to: "cave.map"), slime(x: 900)])
```

A door is a `thing` wherever one is expected: nothing converts it. Getting
the door back is explicit. `match` has an arm per member, and the checker
makes sure none is forgotten:

```tl
for t in l.things {
	match t {
		door d  { print("a door to " + d.to) }
		slime s { s.hp -= 1 }
	}
}
```

Inside an arm, `d` is a `door`, with no checks left to do. For one member,
`is` reads better:

```tl
if t is slime s {
	s.hp -= 1
}
```

A union's own fields are never read, even ones every member has: always get
the member first, so every field access names a sig. `..thing` takes in
another union's members, as a sig embeds fields:

```tl
union actor { ..thing, hero }
```

## Lists

`[T]` is a growable list of `T`. Lists are references, like sigs.

```tl
func list_basics() [int] {
	var xs = [10, 20, 30]
	var empty [vec2] = [] // an empty list needs its type said

	xs[0] = 11
	const n = #xs        // 3: # is the length
	const mid = xs[1..3] // [20, 30], as a new list
	if 20 in xs && n == 3 && #empty == 0 {
		xs << #mid
	}
	return xs // [11, 20, 30, 2]
}
```

### `<<` Moves Things

One operator pushes, pops, inserts and appends. An index on the right takes
that element out of its list; an index on the left says where to put it.

```tl
func recycle(pool [icicle], falling [icicle]) {
	falling << pool[0]     // move the first icicle out of the pool
	falling << icicle()    // push a new one
	falling[0] << icicle() // insert one at the front

	var last = icicle()
	last << falling[#falling - 1] // pop the last one

	pool << falling // append them all; falling is now empty
}
```

### Loops

`for` is the only loop.

```tl
func loops(icicles [icicle]) {
	for i in icicles { // each element
		i.active = true
	}
	for n, i in icicles { // index and element
		i.pos.x = float(n) * 20.0
	}
	for n in 0..3 { // 0, 1, 2
		icicles[n].speed += 1.0
	}

	var budget = 100.0
	for budget > 0.0 { // while
		budget -= 30.0
	}
	for { // forever, until break or return
		break
	}
}
```

Looping over a list of sigs gives the elements themselves, so
`i.active = true` changes the list's icicle.

## Maps

`[K: V]` is a map. Keys can be `int`, `str`, `bool` or an enum, and a map
remembers the order its keys were added in, so looping over one is
predictable.

```tl
func tally(words [str]) [str: int] {
	var counts [str: int] = [:] // the empty map
	for w in words {
		if w in counts {
			counts[w] += 1
		} else {
			counts[w] = 1
		}
	}
	return counts
}

func report(counts [str: int]) {
	for word, n in counts {
		print(word + ": " + str(n))
	}
}

const KEY_NAMES = [dir.left: "A", dir.right: "D"]
```

Reading a key that isn't there is a runtime error rather than a quiet
default, so check with `in` first. `v << m[k]` takes a key out and gives
back its value.

## Strings

Strings are immutable values. `+` joins them, `#` is the length in bytes,
and `==` and `<` compare them.

For text that runs over several lines, a `"""` block holds it exactly as
written, with no escapes. It can be indented along with the code around it:
the closing line's indentation is taken off every line.

```tl
const CREDITS = """
	Icicles
	  by Thomas Mathews

	Thanks for playing.
	"""
```

`CREDITS` starts with `Icicles`, not with a tab, and the second line keeps
its two spaces.

## Functions as Values

A function's name can be used as a value, stored in a field and called
later.

```tl
sig game {
	hero    hero
	icicles [icicle]
	score   int
}

sig button {
	label    str
	on_click func(game)
}

func add_point(g game) { g.score += 1 }

func press(g game) {
	const b = button(label: "+1", on_click: add_point)
	b.on_click(g)

	const quiet = button(label: "nothing")
	quiet.on_click(g) // never set, so it does nothing
}
```

There are no anonymous functions and no closures. A callback gets what it
needs through its parameters, which is why `on_click` takes the `game`. And
since there is no null, a function value that was never set is a function
that does nothing.

There are no methods either. `b.on_click(g)` is a field that holds a
function, and that is the only thing `x.f()` ever means.

## `defer`

Some calls come in pairs: push and pop, begin and end. `defer` sets the
second one aside to run when the block is left, whichever way that happens.

```tl
sig rect {
	x float
	y float
	w float
	h float
}

sig panel {
	rect   rect
	hidden bool
	items  [button]
}

extern func push_clip(r rect)
extern func pop_clip()
extern func draw_text(s str)

func draw_panel(p panel) {
	push_clip(p.rect)
	defer pop_clip() // runs however draw_panel exits
	if p.hidden {
		return // pop_clip() runs here
	}
	for b in p.items {
		draw_text(b.label)
	}
} // and here
```

It belongs to the block, not the function, so a `defer` inside a loop body
runs at the end of every pass, including on `continue` and `break`. The
deferred code is run at the exit, not when the `defer` line is reached, so
it sees values as they are by then. Several in one block run newest first.

A `defer` takes one call, one assignment, or a block:

```tl
func descend(i icicle, dt float) { i.pos.y -= i.speed * dt }

func descend_slowly(i icicle, dt float) {
	const saved = i.speed
	i.speed *= 0.5
	defer i.speed = saved // put it back on the way out
	descend(i, dt)
}
```

## Tests

Tests are part of the language. A `test` block sits at the top level next
to the code it tests:

```tl
test "an icicle on the hero hits it" {
	const h = hero()
	assert hit(h, icicle())
	assert !hit(h, icicle(pos: vec2(x: 50.0)))
}

test "tally counts repeats" {
	const counts = tally(["drip", "drop", "drip"])
	assert counts["drip"] == 2
	assert #counts == 2
}
```

```sh
tlang test hello          # all of them
tlang test hello tally    # those with "tally" in the name
```

Tests are type checked with everything else, so one that has rotted is a
load error like any other, and they are never run by the game. A test
fails on any runtime error. `assert` is the usual way to cause one, and
when its condition is a comparison the message shows both sides:
`assertion failed: 1 == 2`.

`assert` and `fail` aren't only for tests. They work in any function, and
`fail` is how a function gives up with a message:

```tl
func sign(n int) int {
	if n > 0 {
		return 1
	} else if n < 0 {
		return -1
	}
	fail "zero has no sign"
}
```

## Namespaces

Every file so far has shared one set of names. A file can put its names in
a namespace by saying so on its first line:

```tl
namespace ui

sig label {
	text str
}

func draw(l label) {
	print(l.text) // root names are still in reach
}
```

From other files those are `ui::label` and `ui::draw(l)`. Everything is
visible everywhere under its full name, so there are no imports. Several
files can share a namespace, and namespaces don't nest.

## Talking to the Host

A script can't open a window, draw a sprite or play a sound. All of that
belongs to the host, the Rust program the scripts are embedded in, and it
reaches scripts in two forms:

```tl
opaque sprite // a handle the host owns
extern func sprite_load(path str) sprite
extern func sprite_draw(s sprite, x float, y float)
```

An `opaque` is a value a script can hold, pass around and compare, and
nothing else. An `extern func` is a function the host implements.

These are rarely written by hand. The host writes its natives as ordinary
Rust functions, and a macro generates the declarations into a `prelude.tl`
in the script directory. When the program starts, each one is compared with
what the host really registered, so scripts and host can't drift apart
quietly.

The host also owns the main loop. It says which functions it expects to
find in the scripts, typically these two:

```tl
func init() game {
	var g = game()
	for _ in 0..MAX_ICICLES {
		g.icicles << icicle()
	}
	return g
}

func update(g game, dt float) {
	for i in g.icicles {
		fall(i, dt)
		if hit(g.hero, i) {
			g.hero.lives -= 1
		}
	}
}
```

`init` builds the game's state and hands it to the host, which passes it
back to `update` every frame. All of the game's state hangs off that one
value.

That is what makes **hot reload** work. Save a script while the game is
running, and the host loads the new program, checks it, and carries the old
state over onto it: the hero where it was, the icicles still falling. If
the new code doesn't check, the game keeps running the old code and shows
the error. [hot-reload.md](hot-reload.md) has the details, including what
happens to state when a sig's fields change.

### Work That Takes a While

Loading a texture or writing a save file can take longer than a frame. A
host can do that on its own thread and hand the script a **task**: a value
that says whether the work is done, and gives its result once it is.

```tl
extern func texture_load(path str) task sprite
extern func save_write(data str) task

func update(g game, dt float) {
	if ready g.loading { // never waits
		g.hero.sprite = get g.loading
	}
}

func quit(g game) {
	get save_write(encode(g)) // waits until the file is written
}
```

`ready t` asks, without waiting. `get t` gives the value, waiting for it if
it isn't there yet, so checking `ready` first is how a game stays smooth. A
task that produces nothing is a bare `task`, and `get` on it only waits.

Tasks are references like sigs and lists: keep one in a field, or several
in a list. [tasks.md](tasks.md) has the rest, including the host's side.

### When Things Go Wrong at Run Time

The checker catches type errors, but not an index past the end of a list,
a division by zero or a failed `assert`. Those stop the script and hand the
host an error with a stack trace of T functions. What happens next is up
to the host. A typical host stops calling the scripts, shows the error,
and carries on when a reload fixes it.

## What Isn't There

tlang tries to have one way of doing each thing, and leaves out a fair
amount on purpose:

- no null, and no uninitialised values
- no global variables
- no implicit conversions, and no truthiness: a condition is a `bool`
- no methods, classes or inheritance: a union is a closed set of sigs, told
  apart by `match`
- no closures or anonymous functions
- no overloading: each function name means one function
- no shadowing: a local can't reuse the name of another local in scope
- no imports

## Where Next

- [syntax.md](syntax.md): the reference, with the precise rules and the
  grammar
- [hot-reload.md](hot-reload.md): how state survives a reload
- [tasks.md](tasks.md): work from the host that finishes later
- [serialize.md](serialize.md): saving values as text or bytes
- [The `tlang` command](../README.md#the-tlang-command): check, run, test,
  format and benchmark
