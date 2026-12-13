extern func print(s str)

sig vec2 {
	x float
	y float
}

enum dir { up, down }

const MAX = 3

func add(a int, b int) int {
	return a + b
}

func calls(v vec2) {
	add(1)
	add(1, 2, 3)
	add(a: 1, b: 2)
	pritn("x")
	v(1)
	MAX(1)
	dir(1)
	print(add)
	print(vec2)
	print(dir)
	int(1, 2)
	bool(1)
	int("5")
	const x = dir.sideways
}
