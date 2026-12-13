// Nested sigs match structurally at parameters; each instance is checked
// against the real types.
sig pos2 {
	x float
	y float
}

sig pos3 {
	x float
	y float
	z float
}

sig drawable {
	pos pos2
}

sig particle {
	pos  pos3
	life float
}

sig node {
	value    int
	children [node]
}

sig tree {
	value    int
	children [tree]
	label    str
}

func nudge(d drawable) {
	d.pos.x += 1.0
}

func sum(n node) int {
	var total = n.value
	for c in n.children {
		total += sum(c)
	}
	return total
}

func run(p particle, t tree) int {
	nudge(p)
	return sum(t)
}
