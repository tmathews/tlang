// docs/syntax.md §5.2: reset works for some callers but not particle.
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
	pos pos2
}

sig particle {
	pos pos3
}

sig hero {
	pos   pos2
	alive bool
}

func reset(d drawable) {
	d.pos = pos2(x: 0.0, y: 0.0)
}

func ok(h hero) {
	reset(h)
}

func fx(p particle, q particle) {
	reset(p)
	reset(q)
}
