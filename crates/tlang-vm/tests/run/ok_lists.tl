extern func print(s str)

sig item {
	n int
}

func show(xs [int]) {
	var s = "["
	for i, x in xs {
		if i > 0 {
			s += " "
		}
		s += str(x)
	}
	print(s + "]")
}

func main() {
	var xs = [1, 2, 3]
	xs << 4
	show(xs)
	xs[0] << 0
	show(xs)
	var first = -1
	first << xs[0]
	print(str(first))
	show(xs)
	var ys = [10, 20]
	xs << ys
	show(xs)
	show(ys)
	xs << ys
	show(xs[1..3])
	show(xs[0..0])
	xs[2] = 99
	xs[2] += 1
	show(xs)
	var moved = [5]
	moved << xs[0]
	show(moved)
	show(xs)

	// Loop variables over sigs refer to the elements.
	var items = [item(n: 1), item(n: 2)]
	for it in items {
		it.n *= 10
	}
	print(str(items[0].n) + " " + str(items[1].n))

	// Nested lists.
	var grid [[int]] = [[1], [2, 3]]
	const row = grid[1]
	row << 4
	grid[0] << [0]
	print(str(#grid) + " " + str(#grid[2]) + " " + str(grid[2][2]))
}
