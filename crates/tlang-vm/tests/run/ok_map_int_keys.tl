// Int keys: small ones are found by position, the rest by hash. Which
// one a key uses must never show: order, lookups and removal behave the
// same for every key.
extern func print(s str)

func show(m [int: str]) {
	var s = "["
	for k, v in m {
		if #s > 1 {
			s += " "
		}
		s += str(k) + ":" + v
	}
	print(s + "]")
}

func has(m [int: str], keys [int]) str {
	var s = ""
	for k in keys {
		if k in m {
			s += "y"
		} else {
			s += "n"
		}
	}
	return s
}

func main() {
	// Sparse and negative keys first, then the gaps filled in: keys
	// hashed early move into the positions as they grow.
	var m [int: str] = [:]
	m[40] = "forty"
	m[-1] = "minus one"
	m[9] = "nine"
	m[1000000] = "a million"
	for i in 0..12 {
		m[i] = str(i)
	}
	show(m)
	print(has(m, [-1, 0, 9, 11, 12, 40, 41, 1000000, -2]))
	print(m[9] + " " + m[40] + " " + m[-1] + " " + m[1000000])

	// Removing shifts the later entries down, whichever way they're found.
	var gone = ""
	gone << m[9]
	show(m)
	var more = ""
	more << m[-1]
	gone += " " + more
	more << m[0]
	gone += " " + more
	show(m)
	print("removed " + gone + ", " + str(#m) + " left")
	print(has(m, [-1, 0, 1, 9, 10, 40, 1000000]))

	// Removed keys come back at the end.
	m[0] = "zero again"
	m[9] = "nine again"
	m[-1] = "minus one again"
	show(m)
	m[5] = "five replaced"
	print(m[5] + ", " + str(#m) + " entries")

	// Many keys in order, then every other one removed.
	var big [int: str] = [:]
	for i in 0..1000 {
		big[i] = str(i * i)
	}
	for i in 0..500 {
		var v = ""
		v << big[i * 2]
	}
	var sum = 0
	var count = 0
	for k, v in big {
		sum += k
		count += 1
	}
	print(str(count) + " left, keys sum to " + str(sum))
	print(big[999] + " " + big[1] + " " + has([1: "x"], [0, 1, 2]))
}
