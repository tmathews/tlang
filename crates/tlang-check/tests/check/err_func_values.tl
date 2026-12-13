opaque handle

sig vec2 {
	x float
	y float
}

sig vec3 {
	x float
	y float
	z float
}

sig button {
	label    str
	on_click func(button)
	// No default return value, so it must be given.
	make     func() handle
}

const F = length

func length(v vec2) float {
	return v.x + v.y
}

func depth(v vec3) float {
	return v.z
}

func uses(b button, v vec2) {
	// depth needs a z, which a func(vec2) can't promise.
	const f func(vec2) float = depth
	const g func(vec2) float = length
	g(b)
	b.on_click()
	b.label(1)
	b.move(1)
	const length = 3
	var made = button(label: "x")
}

func move(b button, n int) {
}
