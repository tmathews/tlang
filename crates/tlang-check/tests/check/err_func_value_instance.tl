// reset works for anything with pos, but particle's pos is a pos3, which
// reset can't assign a pos2 into: found through the function value.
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

sig effect {
	apply func(drawable)
}

func reset(d drawable) {
	d.pos = pos2()
}

func fx(p particle) {
	const e = effect(apply: reset)
	e.apply(p)
}
