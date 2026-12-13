// Number literals in a loop are loaded once, before it. Nothing may tell:
// each use still sees its own value, in nested loops, returns, calls and
// deferred code.
extern func print(s str)

func twice(n int) int {
	return n * 2
}

func first_over(xs [int], limit int) int {
	for x in xs {
		if x > limit {
			return 100
		}
	}
	return 0
}

func main() {
	// The same literals in nested loops, and as call arguments.
	var total = 0
	for i in 0..3 {
		for j in 0..4 {
			total += i * 10 + j * 10 + twice(10)
		}
		total += 10
	}
	print("nested: " + str(total))

	// A returned literal, then the loop runs again with it intact.
	print("first over: " + str(first_over([1, 5, 9], 4)) + " " + str(first_over([1, 2], 4)))
	var again = 0
	for i in 0..3 {
		again += first_over([i], 0) + 100
	}
	print("again: " + str(again))

	// 0.0 and -0.0 are different literals.
	var signs = ""
	for i in 0..1 {
		var z = 0.0
		var n = -0.0
		signs = str(z) + " " + str(n) + " " + str(1.0 / z) + " " + str(1.0 / n)
	}
	print("signs: " + signs)

	// More literals than are loaded ahead.
	var sum = 0
	for i in 0..2 {
		sum += 1 * 2 + 3 * 4 + 5 * 6 + 7 * 8 + 9 * 10 + 11 * 12 + 13 * 14 + 15 * 16
		sum += 17 * 18 + 19 * 20 + 21 * 22 + 23 * 24
	}
	print("many: " + str(sum))

	// A while condition, break, continue and deferred code.
	var n = 0
	var log = ""
	for n < 20 {
		defer {
			log += "."
		}
		n += 3
		if n % 2 == 0 {
			continue
		}
		if n > 12 {
			break
		}
		log += str(n * 1000)
	}
	print("while: " + str(n) + " " + log)

	// A literal on either side, mixed with floats.
	var f = 0.0
	for i in 0..4 {
		f = f * 0.5 + 2.0 * float(i) - 0.25
	}
	print("floats: " + str(f))
}
