func pick(n int) int {
	return n
}

test "twice" {
	assert pick(1) == 1
}

test "twice" {
	assert pick(1)
	fail 42
}

func uses_fail_as_return(n int) int {
	if n > 0 {
		return n
	}
	fail "negative"
}
