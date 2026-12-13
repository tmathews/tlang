extern func print(s str)

enum dir { idle, left, right }

const SPEED = 2
const FAST = SPEED * 10          // uses SPEED, declared above
const LATER = EARLY + 1          // uses EARLY, declared below
const EARLY = 41
const NAMES = ["a", "b"]

func noisy(label str, value bool) bool {
	print("evaluated " + label)
	return value
}

func name(d dir) str {
	match d {
		dir.left        { return "left" }
		dir.right       { return "right" }
		dir.idle        { return "idle" }
	}
}

func size(n int) str {
	match n {
		0               { return "zero" }
		1, 2, 3         { return "few" }
		-1              { return "negative one" }
		_               { return "many" }
	}
}

func find_pair(target int) str {
	for i in 0..10 {
		for j in 0..10 {
			if i * j == target {
				return str(i) + "x" + str(j)
			}
		}
	}
	return "none"
}

func main() {
	// Short-circuit: the right side isn't evaluated.
	if noisy("a", false) && noisy("b", true) {
		print("unreachable")
	}
	if noisy("c", true) || noisy("d", true) {
		print("or is true")
	}

	print(name(dir.left) + " " + name(dir.idle) + " " + size(0) + " " + size(2) + " " + size(-1) + " " + size(50))
	print(find_pair(12) + " " + find_pair(97))

	var n = 0
	var evens = 0
	for {
		n += 1
		if n > 10 {
			break
		}
		if n % 2 == 1 {
			continue
		}
		evens += 1
	}
	print(str(evens))

	var countdown = 3
	for countdown > 0 {
		countdown -= 1
	}
	print(str(countdown))

	print(str(FAST) + " " + str(LATER) + " " + NAMES[1] + " " + str(#NAMES))
}
