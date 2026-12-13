// Tests are checked like functions; fail counts as leaving one. A test
// declared before the functions it calls must not disturb their signatures.
test "signs" {
	assert sign(5) == 1
	assert sign(-5) == -1
}

func sign(n int) int {
	if n > 0 {
		return 1
	} else if n < 0 {
		return -1
	}
	fail "zero has no sign"
}
