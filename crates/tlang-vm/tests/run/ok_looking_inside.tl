// Fields and elements read on the way to something inside them aren't held
// (`Op::GetFieldRef`). The cases after the first are those where they must
// be: a call in between puts another object in their place.
extern func print(s str)

sig vec2 {
	x float
	y float
}

sig body {
	pos   vec2
	trail [vec2]
	rows  [[int]]
	names [str: int]
}

func replace_pos(b body) float {
	b.pos = vec2(x: 100.0, y: 100.0)
	return 1.0
}

func replace_trail(b body) vec2 {
	b.trail = []
	return vec2(x: 7.0, y: 7.0)
}

func replace_rows(b body) int {
	b.rows = [[0, 0], [0, 0]]
	return 1
}

func show(b body) {
	var s = str(b.pos.x) + "," + str(b.pos.y) + " trail " + str(#b.trail)
	for row in b.rows {
		s += " |"
		for n in row {
			s += " " + str(n)
		}
	}
	print(s)
}

func main() {
	const b = body()
	b.pos.x = 1.0
	b.pos.y += b.pos.x * 2.0
	b.trail << vec2(x: b.pos.x, y: b.pos.y)
	b.trail[0].x += 0.5
	b.rows = [[1, 2], [3, 4]]
	b.rows[1][0] += b.rows[0][1] * 10
	b.rows[0] << [5, 6]
	b.trail[1] << vec2(x: b.trail[0].y)
	b.names["a"] = 1
	print(str(b.trail[0].x) + " " + str(#b.rows[0]) + " " + str(b.rows[2][0..2][0]))
	print(str("a" in b.names) + " " + str(3 in b.rows[1]) + " " + str(#b.names))
	show(b)

	// The old `pos` is the one written to, and nothing holds it after.
	b.pos.x += replace_pos(b)
	show(b)
	const old_trail = b.trail
	b.trail << replace_trail(b)
	print(str(#old_trail) + " " + str(#b.trail))
	const old_rows = b.rows
	b.rows[replace_rows(b)][0] = 9
	b.rows[0][replace_rows(b)] += replace_rows(b)
	print(str(old_rows[1][0]) + " " + str(old_rows[0][1]))
	show(b)
}
