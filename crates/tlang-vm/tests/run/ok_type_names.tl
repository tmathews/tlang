extern func print(s str)

sig vec2 {
	x float
	y float
}

sig body {
	pos vec2
}

sig icicle {
	pos    vec2
	active bool = true
}

func lowest(xs [T body]) T {
	var best T = xs[0]
	for b in xs {
		if b.pos.y < best.pos.y {
			best = b
		}
	}
	return best
}

func main() {
	const icicles = [
		icicle(pos: vec2(x: 1.0, y: 50.0)),
		icicle(pos: vec2(x: 2.0, y: 10.0)),
		icicle(pos: vec2(x: 3.0, y: 30.0)),
	]
	// The icicle itself comes back, so this switches off the one in the list.
	const i = lowest(icicles)
	i.active = false
	for x in icicles {
		print(str(x.pos.x) + ": " + str(x.active))
	}
}
