opaque sprite

sig vec2 {
	x float
	y float
}

sig hero {
	pos    vec2
	sprite sprite
	hp     int = 3
}

sig named {
	name str
}

func make(s sprite, n named) {
	var a = hero()
	var b = hero(sprite: s, hp: 2.5, hpp: 1)
	var c = vec2(1.0, 2.0)
	var d = vec2(x: 1.0, x: 2.0)
	var e = sprite()
	var f = vec2(n)
	var g = hero(sprite: s, pos: vec2(), sprite: s)
}
