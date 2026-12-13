// What tasks refuse.
opaque sprite

sig vec2 {
	x float
	y float
}

sig vec3 {
	x float
	y float
	z float
}

extern func texture_load(path str) task sprite
extern func save_write(data str) task
extern func corner() task vec3

// A task of an opaque has no default, so the field must be given.
sig holder {
	tex task sprite
}

// An unassigned task holds its type's default: this one would be infinite.
sig node {
	next task node
}

const LATER = [save_write("x")]

func length(v T vec2, t task T) float {
	return v.x
}

func main() {
	const h = holder()
	const n = 3
	if ready n {
	}
	const s sprite = get "name"
	const saved = save_write("state")
	const nothing = get saved
	use(get saved)
	// Task types match exactly, like function types.
	const flat task vec2 = corner()
	const tex task sprite = save_write("state")
	const keyed [task: int] = [:]
}

func use(s sprite) {}
