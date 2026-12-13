// Int and float arithmetic in a counting loop.
extern func print(s str)

func main() {
	var s = 0.0
	var k = 0
	for i in 0..20000000 {
		s += float(i) * 0.5
		k += i % 7
	}
	print(str(int(s) % 1000000) + " " + str(k))
}
