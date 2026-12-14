union thing { door, spawn, slime }

union actor {
	..thing,
	hero,
	ui::cursor,
}

func step(t thing) {
	match t {
		door d       { go(d.to) }
		slime s      { s.x += 1 }
		spawn, hero  {}
		ui::cursor c {}
		_            {}
	}
	if t is door d {
		go(d.to)
	} else if t is slime && alive {
		print("slime")
	}
	assert !(t is spawn)
}
