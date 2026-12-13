func f() {
	defer return
	defer var x = 1
	defer if a {
		b()
	}
	defer
	defer { return }
	ok()
}
