const LIMITS = [1, 2, 3]

sig vec2 {
	x float
	y float
}

func mutate(p vec2, xs [int]) {
	p = vec2()
	p.x = 1.0
	const c = 1
	c = 2
	for i in 0..3 {
		i = 5
	}
	LIMITS << 4
	LIMITS[0] = 9
	var n = 0
	n << LIMITS[0]
	xs << "nope"
	n << 5
	xs << 1.5
}
