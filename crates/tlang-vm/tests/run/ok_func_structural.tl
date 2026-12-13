// Calling through a function value matches arguments like a direct call.
extern func print(s str)

sig vec2 {
	x float
	y float
}

sig vec3 {
	x float
	y float
	z float
}

sig point {
	x float
}

func length(v vec2) float {
	return v.x + v.y
}

func push(v vec2) {
	v.x += 1.0
}

// Fits func(vec2): anything passed as a vec2 has an x.
func shift(p point) {
	p.x += 100.0
}

sig tool {
	measure func(vec2) float
	nudge   func(vec2)
}

func main() {
	const t = tool(measure: length, nudge: push)
	const a = vec2(x: 1.0, y: 2.0)
	const b = vec3(x: 10.0, y: 20.0, z: 30.0)
	print(str(t.measure(a)) + " " + str(t.measure(b)))

	// The function changes the real b, not a copy.
	t.nudge(b)
	print(str(b.x) + " " + str(b.z))

	// A function with fewer needs fits, and a value can be re-stored.
	const u = tool(measure: length, nudge: shift)
	u.nudge(b)
	print(str(b.x))
	const kept = u.nudge
	kept(a)
	print(str(a.x))

	// A structurally matched function stored as a value of its own type.
	const p = push
	p(b)
	print(str(b.x))
}
