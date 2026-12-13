// reset is stored as a func(drawable) value, which is then used as a
// func(particle): the call passes a particle, which reset can't take.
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

sig hooks {
	each func(particle)
}

func reset(d drawable) {
	d.pos = pos2()
}

func run(p particle) {
	var f func(drawable) = reset
	const h = hooks(each: f)
	h.each(p)
}
