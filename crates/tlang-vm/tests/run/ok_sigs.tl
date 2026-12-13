extern func print(s str)

sig vec2 {
	x float
	y float = 1.0
}

sig body {
	pos  vec2
	size vec2 = vec2(x: 2.0, y: 2.0)
	tags [str]
}

sig named {
	..body
	name str = "anon"
}

func describe(v vec2) str {
	return "(" + str(v.x) + ", " + str(v.y) + ")"
}

func main() {
	// Defaults, including nested and embedded ones.
	var n = named()
	print(describe(n.pos) + " " + describe(n.size) + " " + n.name + " " + str(#n.tags))

	// Sigs are references: both names see the change.
	var a = vec2(x: 1.0)
	var b = a
	b.x = 5.0
	print(describe(a) + " " + str(a == b))

	// Each construction evaluates defaults again: no sharing.
	var n2 = named()
	n2.size.x = 9.0
	n2.tags << "fresh"
	print(describe(n.size) + " " + str(#n.tags) + " " + describe(n2.size) + " " + str(#n2.tags))

	// Copy construction is shallow, and overrides apply after the copy.
	var c = body(n, size: vec2(x: 7.0))
	c.pos.x = 3.0
	print(describe(c.size) + " " + describe(n.pos))
	print(str(c.pos == n.pos) + " " + str(c.tags == n.tags))

	// A value that reads the variable it's assigned to.
	a = vec2(x: a.y, y: a.x)
	print(describe(a))
}
