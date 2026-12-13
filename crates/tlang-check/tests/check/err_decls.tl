sig vec2 {
	x float
	y float
	x int
}

sig vec2 {
	a int
}

sig int {
	a int
}

sig a {
	..b
}

sig b {
	..a
}

sig parent {
	child child
}

sig child {
	parent parent
}

sig bad_types {
	pos vecc2
	f   helper
}

enum dir { up, down, up }

const LOOP_A = LOOP_B + 1
const LOOP_B = LOOP_A + 1
const HOLDS_SIG = vec2()

func helper(x int, x int) {
}
