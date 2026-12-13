// A missing field is reported at the call, never deferred.
sig vec2 {
	x float
	y float
}

sig body {
	pos  vec2
	size vec2
}

sig particle {
	pos  vec2
	life float
}

func fall(b body, dt float) {
	b.pos.y -= 9.8 * dt
}

func tick(p particle) {
	fall(p, 0.016)
}
