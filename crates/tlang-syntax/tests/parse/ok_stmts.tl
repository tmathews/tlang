func stmts(g game, xs [int]) int {
	var x = 0
	var y float = 1.0
	const p = vec2()
	x = 1
	x += 1
	x -= 1
	x *= 2
	x /= 2
	x %= 2
	p.x = 2.0
	xs[0] = 5
	xs << 4
	x << xs[0]
	xs[2] << 9
	xs << ys
	if x < 1 {
		return 1
	} else if x < 2 {
		return 2
	} else {
		x = 3
	}
	if done { return 0 }
	for {
		break
	}
	for x < 10 {
		x += 1
		continue
	}
	for _ in 0..10 {}
	for v in xs {}
	for i, v in xs {}
	match g.facing {
		dir.left        { x -= 1 }
		dir.right       { x += 1 }
		dir.idle        {}
	}
	match x {
		0, 1 { print("small") }
		_    { print("big") }
	}
	return
}
