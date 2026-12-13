// Tasks type check: `task T` and a bare `task`, `ready` and `get`.
opaque sprite

sig vec2 {
	x float
	y float
}

extern func texture_load(path str) task sprite
extern func points_load() task [vec2]
extern func save_write(data str) task

sig loading {
	// Unassigned, these are done already and hold their type's default.
	count  task int
	points task [vec2]
	saved  task
	queue  [task sprite]
}

func step(l loading) int {
	var total = 0
	if ready l.count {
		total += get l.count
	}
	for p in get l.points {
		total += int(p.x)
	}
	// A bare task has nothing to give: `get` on it is a statement.
	get l.saved
	l.saved = save_write("state")
	l.queue << texture_load("hero.png")
	if #l.queue > 0 && ready l.queue[0] {
		use(get l.queue[0])
	}
	// Tasks are references, compared by identity.
	const same = l.saved
	assert same == l.saved
	return total + int((get points_load())[0].y)
}

func use(s sprite) {}

func pass(t task sprite) task sprite {
	return t
}

func main() {
	const l = loading()
	step(l)
	const t = pass(texture_load("a.png"))
	const done bool = ready t
}
