func forever(n int) int {
	return forever(n + 1)
}

func main() {
	forever(0)
}
