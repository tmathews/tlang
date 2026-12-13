// reset is only ever stored in menu.on_open and called with a sprite, but
// effects.on_spawn has the same type, so the checker counts reset as able to
// reach it: reach is tracked per function type, not per field.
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

sig sprite {
	pos pos2
}

sig particle {
	pos pos3
}

sig menu {
	on_open func(drawable)
}

sig effects {
	on_spawn func(drawable)
}

func reset(d drawable) {
	d.pos = pos2()
}

func fade(d drawable) {
	d.pos.x = 0.0
}

func open(s sprite) {
	const m = menu(on_open: reset)
	m.on_open(s)
}

func spawn(p particle) {
	const e = effects(on_spawn: fade)
	e.on_spawn(p)
}
