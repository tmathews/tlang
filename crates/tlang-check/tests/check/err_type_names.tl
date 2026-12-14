sig vec2 {
	x float
	y float
}

sig body {
	pos vec2
}

sig icicle {
	pos    vec2
	active bool
}

sig hero {
	pos   vec2
	alive bool
}

func swap_pos(a T body, b T) {
	const p = a.pos
	a.pos = b.pos
	b.pos = p
}

func lowest(xs [T body]) T {
	return xs[0]
}

// Returns a copy, which is only a `T` when `T` is `body`.
func first_copy(xs [T body]) T {
	return body(xs[0])
}

func bad_bound(n T int) {
}

func taken(v vec2 body) {
}

func twice(a T body, b T body) {
}

func late(a body) T body {
	return a
}

extern func native(b T body)

func apply(x T body, f func(T)) {
	f(x)
}

func uses(i icicle, h hero, ics [icicle]) {
	swap_pos(i, h)
	const f = lowest
	first_copy(ics)
}
