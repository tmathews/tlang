namespace ui

sig button {
	..::rect
	label str
}

func draw(b button) ::vec2 {
	::draw(b.label)
	const a = gfx::align.left
	const c = gfx::color(r: 1.0)
	return ::vec2(x: gfx::WIDTH)
}
