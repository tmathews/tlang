// The same function runs on sigs that keep its fields in different slots.
extern func print(s str)

sig vec2 {
	x float
	y float
}

sig drawable {
	pos  vec2
	name str
}

sig hero {
	alive bool
	hp    int
	name  str
	pos   vec2
}

sig rock {
	pos  vec2
	name str
}

sig pos3 {
	x float
	y float
	z float
}

sig particle {
	life float
	pos  pos3
	name str
}

func show(d drawable) {
	print(d.name + " at " + str(d.pos.x) + "," + str(d.pos.y))
}

func nudge(d drawable) {
	d.pos.x += 1.0
	show(d)
}

func show_all(ds [drawable]) {
	for d in ds {
		nudge(d)
	}
}

func main() {
	var h = hero(name: "hero", hp: 3, pos: vec2(x: 1.0, y: 2.0))
	var p = particle(name: "spark", pos: pos3(x: 5.0, y: 6.0, z: 7.0))
	show(h)
	show(p)
	nudge(h)
	nudge(p)
	print(str(h.hp) + " " + str(p.pos.z))
	show_all([rock(name: "a"), rock(name: "b")])
}
