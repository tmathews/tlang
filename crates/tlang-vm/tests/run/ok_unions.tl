extern func print(s str)

sig door {
	x  int
	to str = "cave"
}

sig spawn {
	x int
}

sig slime {
	x  int
	hp int = 3
}

sig hero {
	x    int
	name str = "ann"
}

union thing { door, spawn, slime }
union actor { ..thing, hero }

sig level {
	things [thing]
	focus  thing
}

func x_of(t thing) int {
	match t {
		door d  { return d.x }
		spawn s { return s.x }
		slime s { return s.x }
	}
	return 0
}

func describe(a actor) str {
	match a {
		door d          { return "door to " + d.to }
		slime s         { return "slime with " + str(s.hp) }
		hero h          { return "hero " + h.name }
		_               { return "something else" }
	}
	return ""
}

func main() {
	var l = level(things: [slime(x: 30), door(x: 10), spawn(x: 20)])
	// A field of a union type starts as its first member's default.
	if l.focus is door d {
		print("focus is a door to " + d.to)
	}
	l.things << slime(x: 5, hp: 1)

	// Change a member through its name: the list holds the same object.
	for t in l.things {
		if t is slime s {
			s.hp -= 1
		}
	}

	// Sort by a field every member has, read through a match.
	var sorted [thing] = []
	for t in l.things {
		var at = #sorted
		for i, u in sorted {
			if x_of(t) < x_of(u) && at == #sorted {
				at = i
			}
		}
		sorted[at] << t
	}
	for t in sorted {
		var a actor = hero()
		match t {
			door d          { a = d }
			slime s         { a = s }
			spawn           { a = hero(name: "from a spawn") }
		}
		print(str(x_of(t)) + ": " + describe(a))
	}

	var t thing = l.things[0]
	print("is slime: " + str(t is slime) + ", is door: " + str(t is door))
	if t is door {
		print("wrong")
	} else if t is slime s {
		print("slime hp " + str(s.hp))
	} else {
		print("wrong too")
	}
	assert l.things[0] == t
}
