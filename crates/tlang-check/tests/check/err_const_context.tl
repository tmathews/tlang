extern func rand() int

func helper() int {
	return 1
}

const A = helper()
const B = rand()

sig s {
	a int = helper()
	b int = "text"
}
