// Comparisons in conditions, counting loops and adding constants: each
// has a fused form in the bytecode, which must behave like the plain one.
extern func print(s str)

sig counter {
	n int
}

func main() {
	// Ranges that run no times, once, and from a negative start.
	var runs = 0
	for i in 5..5 {
		runs += 1
	}
	for i in 7..3 {
		runs += 1
	}
	print("empty ranges: " + str(runs))
	for i in 3..4 {
		print("once: " + str(i))
	}
	var sum = 0
	for i in -3..3 {
		sum += i
	}
	print("sum -3..3: " + str(sum))

	// break and continue, in a range and over a list.
	var seen = ""
	for i in 0..10 {
		if i % 2 == 1 {
			continue
		}
		if i >= 7 {
			break
		}
		seen = seen + str(i)
	}
	print("evens before 7: " + seen)
	var xs = [10, 20, 30, 40]
	var total = 0
	for x in xs {
		if x == 20 {
			continue
		}
		if x > 30 {
			break
		}
		total += x
	}
	print("list total: " + str(total))
	var empty [int] = []
	for x in empty {
		print("never")
	}

	// Every comparison, on ints and floats, both ways.
	var a = 1
	var b = 2
	var out = ""
	if a < b { out = out + "<" }
	if a <= b { out = out + "<=" }
	if b > a { out = out + ">" }
	if b >= a { out = out + ">=" }
	if a > b { out = out + "!" }
	if a >= b { out = out + "!" }
	if a <= a { out = out + "<=self" }
	if a >= a { out = out + ">=self" }
	print("ints: " + out)
	var f = 1.5
	var g = 2.5
	out = ""
	if f < g { out = out + "<" }
	if f <= g { out = out + "<=" }
	if g > f { out = out + ">" }
	if g >= f { out = out + ">=" }
	if f > g { out = out + "!" }
	if f >= g { out = out + "!" }
	print("floats: " + out)

	// A NaN compares false every way.
	var zero = 0.0
	var nan = zero / zero
	out = ""
	if nan < 1.0 { out = out + "<" }
	if nan <= 1.0 { out = out + "<=" }
	if nan > 1.0 { out = out + ">" }
	if nan >= 1.0 { out = out + ">=" }
	if 1.0 < nan { out = out + "<" }
	print("nan: [" + out + "]")

	// while loops on a comparison.
	var n = 0
	for n < 5 {
		n += 2
	}
	print("while: " + str(n))
	var x = 10.0
	for x >= 1.0 {
		x = x / 2.0
	}
	print("halved: " + str(x))

	// Adding and subtracting constants, in expressions and assignments.
	var k = 5
	print("k + 1: " + str(k + 1))
	print("k - 1: " + str(k - 1))
	print("k + -3: " + str(k + -3))
	print("k - 3000000000: " + str(k - 3000000000))
	k -= 7
	print("k -= 7: " + str(k))
	var c = counter()
	c.n += 3
	c.n -= 1
	print("field: " + str(c.n))
	var ys = [1, 2]
	ys[1] += 40
	ys[0] -= 2
	print("index: " + str(ys[0]) + " " + str(ys[1]))
	var m = ["a": 1]
	m["a"] += 9
	print("map: " + str(m["a"]))
}
