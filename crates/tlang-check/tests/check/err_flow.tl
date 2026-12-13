func no_return(x int) int {
	if x > 0 {
		return 1
	}
}

func returns_value() {
	return 5
}

func missing_value() int {
	return
}

func loops() {
	break
	for {
		break
	}
	continue
}

func nothing() {
}

func uses_nothing() {
	var x = nothing()
	const y = 1 + nothing()
}
