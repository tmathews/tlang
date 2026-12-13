extern func print(s str)

func twice(n int) int {
	{
		defer print("leaving twice's block")
		return n * 2
	}
}

func main() {
	var x = 1
	{
		var y = 2
		defer print("first block exits")
		print("x + y = " + str(x + y))
	}
	{
		var y = "a new y"
		print(y)
	}
	// A block's deferred code runs at its end, before the rest of the pass.
	for i in 0..3 {
		{
			defer print("block " + str(i) + " exits")
			if i == 2 {
				break
			}
		}
		print("pass " + str(i) + " ends")
	}
	print(str(twice(21)))
}
