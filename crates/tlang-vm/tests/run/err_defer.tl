extern func print(s str)

func check(n int) {
	print("start")
	defer print("100 / n = " + str(100 / n))
	print("body")
}

func main() {
	check(0)
}
