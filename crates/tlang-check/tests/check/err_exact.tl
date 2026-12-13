// Outside function parameters, sig types must match exactly.
sig vec2 {
	x float
	y float
}

sig vec3 {
	x float
	y float
	z float
}

sig holder {
	pos   vec2
	trail [vec2]
}

func exact(h holder, v vec3) vec2 {
	var a vec2 = v
	h.pos = v
	h.trail << v
	var vs [vec2] = [v]
	return v
}
