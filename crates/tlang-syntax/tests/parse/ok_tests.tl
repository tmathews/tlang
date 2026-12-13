func add(a int, b int) int {
	return a + b
}

test "add adds" {
	assert add(1, 2) == 3
	if add(2, 2) != 4 {
		fail "2 + 2 is " + str(add(2, 2))
	}
}
