func main() {
	var m = [1: 1, 2: 2]
	for k, v in m {
		m[k + 10] = v
	}
}
