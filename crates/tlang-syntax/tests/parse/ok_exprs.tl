func exprs() {
	// precedence: * over +, + over comparison, comparison over &&, && over ||
	print(1 + 2 * 3 - 4 / 2 % 3)
	print(a < b + 1 && c == d || !e)
	print((1 + 2) * 3)
	print(-x * -y)
	print(#xs + #name)
	print(a.b.c[1].d)
	print(xs[1..#xs - 1])
	print(1.5e3, 0xff, 0b11, 1_000, "esc\t\"q\"", true, false)
	print([1, 2, 3], [])
	print(vec2(x: 1.0, y: 2.0), vec2(), rect(r, x: 0.0))
	print(int(3.9), float(n), str(dir.left))
	print((a < b) == (c < d))
}
