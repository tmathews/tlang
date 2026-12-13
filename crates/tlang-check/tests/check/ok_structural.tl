// One function, one instance per concrete type passed to it.
opaque sprite
extern func sprite_load(path str) sprite
extern func sprite_draw(s sprite, x float, y float)

sig vec2 {
	x float
	y float
}

sig drawable {
	pos    vec2
	sprite sprite
}

sig hero {
	pos    vec2
	sprite sprite
	alive  bool = true
}

sig icicle {
	pos    vec2
	sprite sprite
	speed  float = 4.0
}

func draw(d drawable) {
	sprite_draw(d.sprite, d.pos.x, d.pos.y)
}

// Generic over its parameter too: calls draw with whatever it was given.
func draw_twice(d drawable) {
	draw(d)
	draw(d)
}

func frame(h hero, icicles [icicle]) {
	draw(h)
	for i in icicles {
		draw_twice(i)
	}
}
