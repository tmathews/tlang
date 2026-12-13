// Every kind of top-level declaration.
opaque sprite
extern func sprite_load(path str) sprite
extern func print(s str)

enum dir { idle, left, right }

enum key {
	left,
	right,
	confirm,
}

sig vec2 {
	x float
	y float
}

sig body {
	pos  vec2
	size vec2
}

sig icicle {
	..body
	sprite sprite
	active bool
	speed  float = 4.0
	trail  [vec2]
}

const MAX = 56
const TIMES [int] = [0, 15, 30,
                     45, 60]

func noop() {
}

func first(xs [[int]]) [int] {
	return xs[0]
}
