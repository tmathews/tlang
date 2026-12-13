// Reading and writing sig fields, through a sig held in another.
extern func print(s str)

sig vec2 {
	x float
	y float
}

sig particle {
	pos vec2
	vel vec2
}

func step(p particle, dt float) {
	p.vel.y -= 9.8 * dt
	p.pos.x += p.vel.x * dt
	p.pos.y += p.vel.y * dt
}

func main() {
	var ps [particle] = []
	for i in 0..1000 {
		ps << particle(vel: vec2(x: float(i), y: 0.0))
	}
	for f in 0..2000 {
		for p in ps {
			step(p, 0.016)
		}
	}
	print(str(int(ps[10].pos.x * 1000.0)))
}
