sig door {
	x  int
	to str
}

sig spawn {
	x int
}

sig slime {
	x int
}

enum dir { left, right }

union thing { door, spawn }
union twice { door, door }
union bad { dir, nothing, ..door }
union loop_a { ..loop_b, spawn }
union loop_b { ..loop_a, slime }
union named { thing }

func f(t thing) {
	match t {
		door d {}
	}
	match t {
		door  {}
		slime {}
		spawn {}
		door  {}
	}
	var n = 3
	match n {
		door d {}
		_      {}
	}
	if n is door {
	}
	print(t.x)
	var x = t is door d
	var u thing = slime(x: 1)
	var v = thing()
	var w = thing
}

extern func print(n int)
