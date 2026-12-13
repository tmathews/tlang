extern func print(s str)

func ratio(a int, b int) int {
	return a / b
}

func average(total int, count int) int {
	return ratio(total, count)
}

func main() {
	print(str(average(10, 2)))
	print(str(average(10, 0)))
}
