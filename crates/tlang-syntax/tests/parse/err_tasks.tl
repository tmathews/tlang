// `task`, `ready` and `get` are keywords.
func get(id int) int {
	return id
}

func main() {
	var ready = true
	const task = 1
	ready
	get
}

sig s {
	get int
}
