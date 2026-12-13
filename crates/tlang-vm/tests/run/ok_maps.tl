extern func print(s str)

enum dir { up, down }

const NAMES = [1: "one", 2: "two"]

sig body {
	pos float
}

sig hero {
	hp  int
	pos float
}

func show(m [str: int]) {
	var s = "["
	for k, v in m {
		if #s > 1 {
			s += " "
		}
		s += k + ":" + str(v)
	}
	print(s + "]")
}

func furthest(bodies [str: body]) str {
	var best = ""
	var at = -1.0
	for name, b in bodies {
		if b.pos > at {
			best = name
			at = b.pos
		}
	}
	return best
}

func main() {
	var m = ["b": 2, "a": 1]
	m["c"] = 3
	show(m)
	// Replacing a value keeps its place; removing shifts the rest.
	m["b"] = 20
	show(m)
	var gone = 0
	gone << m["b"]
	print(str(gone) + " " + str(#m))
	show(m)
	m["a"] += 5
	show(m)
	print(str("a" in m) + " " + str("b" in m) + " " + str(3 in [1, 2, 3]) + " " + str(4 in [1, 2, 3]))

	var empty [dir: [int]] = [:]
	empty[dir.down] = [1]
	const row = empty[dir.down]
	row << 2
	print(str(#empty[dir.down]) + " " + str(dir.up in empty))

	print(NAMES[2])
	print(furthest(["x": hero(pos: 1.0), "y": hero(hp: 3, pos: 5.0)]))
}
