// A tour of statements and expressions that must all check.
extern func print(s str)

enum dir { idle, left, right }

const SPEED = 3.0
const DOUBLE = SPEED * 2.0       // uses a constant declared above
const LATER = EARLY + 1          // and one declared below
const EARLY = 41
const TIMES [int] = [0, 15, 30]

sig vec2 {
	x float
	y float
}

sig body {
	pos  vec2
	size vec2 = vec2(x: 1.0, y: 1.0)
}

sig player {
	..body
	facing dir
	name   str = "hero"
	trail  [vec2]
}

func step(p player, dt float) {
	match p.facing {
		dir.left  { p.pos.x -= SPEED * dt }
		dir.right { p.pos.x += SPEED * dt }
		dir.idle  {}
	}
	p.trail << vec2(p.pos)
	if #p.trail > 10 {
		var dropped = vec2()
		dropped << p.trail[0]
	}
}

func label(d dir) str {
	match d {
		dir.idle { return "idle" }
		_        { return str(d) }
	}
}

func classify(n int) str {
	match n {
		0, 1  { return "small" }
		-1    { return "negative" }
		_     { return "big: " + str(n) }
	}
}

func find(xs [int], want int) int {
	for i, x in xs {
		if x == want {
			return i
		}
	}
	return -1
}

func forever() int {
	var n = 0
	for {
		n += 1
		if n > 10 {
			return n
		}
	}
}

func lists() {
	var xs [int] = []
	xs << 1
	xs << [2, 3]
	xs[0] << 0
	var first = 0
	first << xs[0]
	const middle = xs[1..#xs - 1]
	for i in 0..#middle {
		print(str(middle[i]))
	}
	print(str(float(int(2.5)) / 2.0))
	print(str(TIMES[0] + LATER) + label(dir.left) + classify(find(xs, 2)))
}

func init() player {
	var p = player()
	p.facing = dir.right
	step(p, 0.016)
	print(str(forever()))
	return p
}
