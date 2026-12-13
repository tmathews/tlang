extern func print(s str)

sig vec2 {
	x float
	y float
}

sig body {
	pos vec2
}

sig rock {
	pos  vec2
	mass float
}

sig button {
	label    str
	on_click func(button)
	score    func(int) int
}

func greet(b button) {
	print("clicked " + b.label)
}

func double(n int) int {
	return n * 2
}

func nudge(b body, by float) {
	b.pos.x += by
}

func apply(f func(int) int, n int) int {
	return f(f(n))
}

func pick(big bool) func(int) int {
	if big {
		return double
	}
	return inc
}

func inc(n int) int {
	return n + 1
}

func main() {
	// Stored in fields; unassigned ones do nothing / return the default.
	var ok = button(label: "ok", on_click: greet, score: double)
	var blank = button(label: "blank")
	ok.on_click(ok)
	blank.on_click(blank)
	print(str(ok.score(21)) + " " + str(blank.score(21)))

	// In a list and a map, passed and returned.
	const steps = [double, inc, double]
	var n = 1
	for f in steps {
		n = f(n)
	}
	print(str(n) + " " + str(apply(double, 3)) + " " + str(pick(false)(5)))
	const named = ["double": double, "inc": inc]
	print(str(named["inc"](9)))

	// A structurally matched function, pinned to one type.
	const push func(rock, float) = nudge
	var r = rock(mass: 2.0)
	push(r, 1.5)
	print(str(r.pos.x))

	// Equality is identity of the function.
	print(str(ok.score == double) + " " + str(ok.score == inc) + " " + str(blank.score == blank.score))
}
