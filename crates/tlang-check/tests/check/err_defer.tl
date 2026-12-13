extern func print(s str)

func leaves(n int) int {
	defer {
		if n > 0 {
			return 1
		}
	}
	for i in 0..n {
		defer {
			if i == 2 {
				break
			}
			continue
		}
	}
	return 0
}

// A loop inside deferred code is its own to leave.
func fine() {
	defer {
		for i in 0..3 {
			if i == 1 {
				break
			}
		}
	}
}

// Names resolve where the defer is written: `later` doesn't exist yet.
func too_soon() {
	defer print(later)
	const later = "x"
}
