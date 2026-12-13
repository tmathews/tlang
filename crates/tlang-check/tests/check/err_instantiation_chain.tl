// The error is three calls deep; it's reported where `particle` came in.
sig pos2 {
	x float
	y float
}

sig pos3 {
	x float
	y float
	z float
}

sig drawable {
	pos pos2
}

sig particle {
	pos pos3
}

func clear(v pos2) {
	v.x = 0.0
}

func origin() pos2 {
	return pos2()
}

func center(d drawable) {
	d.pos = origin()
}

func reset(d drawable) {
	center(d)
}

func spawn(p particle) {
	reset(p)
}
