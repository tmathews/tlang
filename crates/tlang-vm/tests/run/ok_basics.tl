extern func print(s str)

enum dir { idle, left, right }

func main() {
	print(str(1 + 2 * 3 - 4 / 2 % 3))
	print(str(7 / 2) + " " + str(-7 / 2) + " " + str(7 % 3) + " " + str(-7 % 3))
	print(str(1.5 * 2.0) + " " + str(1.0 / 4.0) + " " + str(-0.5))
	print(str(int(3.9)) + " " + str(int(-3.9)) + " " + str(float(3)))
	print(str(dir.right) + " " + str(int(dir.right)))
	print(str(true && !false) + " " + str(1 < 2) + " " + str(2.0 >= 2.5))
	print(str("abc" < "abd") + " " + str("b" > "a") + " " + str(#"héllo"))
	var s = "a"
	s += "b"
	s += str(3)
	print(s)
	var n = 10
	n -= 3
	n *= 2
	n /= 4
	n %= 2
	print(str(n))
	print(str(0xff + 0b101 + 1_000))
}
