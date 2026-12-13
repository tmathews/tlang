// Growing a list by pushing, then going over it.
extern func print(s str)

func main() {
	var total = 0
	for r in 0..10 {
		var xs [int] = []
		for i in 0..1000000 {
			xs << i
		}
		for x in xs {
			total += x % 3
		}
	}
	print(str(total))
}
