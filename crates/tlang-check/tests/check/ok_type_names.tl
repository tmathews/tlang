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

// The element that came in, not a copy.
func lowest(xs [T body]) T {
	var best T = xs[0]
	for b in xs {
		if b.pos.y < best.pos.y {
			best = b
		}
	}
	return best
}

// Both the same sig, whatever it is.
func swap_pos(a T body, b T) {
	const p = a.pos
	a.pos = b.pos
	b.pos = p
}

func by_name(m [str: T body], name str) T {
	return m[name]
}

func active(xs [T icicle]) [T] {
	var out [T] = []
	for x in xs {
		if x.active {
			out << x
		}
	}
	return out
}

func update(icicles [icicle], h hero, named [str: hero]) {
	const i = lowest(icicles)
	i.active = false
	const lowest_hero = lowest([h])
	lowest_hero.alive = false
	const a = by_name(named, "a")
	a.alive = true
	swap_pos(icicles[0], icicles[1])
	for x in active(icicles) {
		x.active = false
	}
}
