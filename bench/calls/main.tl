// Recursive calls: a call and a return for every few instructions.
extern func print(s str)

func fib(n int) int {
	if n < 2 {
		return n
	}
	return fib(n - 1) + fib(n - 2)
}

func main() {
	print(str(fib(32)))
}
