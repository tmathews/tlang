sig button {
	on_click func(game, button)
	score    func(int) int
}

func make() func(vec2) float {
	return length
}

func use(b button, handlers [func(game)], g game) {
	b.on_click(g, b)
	handlers[0](g)
	const n = b.score(3)
}
