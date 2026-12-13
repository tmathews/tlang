namespace ui

const WIDTH = 480

enum align { left, center, right }

sig button {
	// Root types are visible bare; `::` names one this namespace shadows.
	pos   vec2
	label str
	align align
}

// Shadows the root's draw: inside ui, `draw` is this one.
func draw(b button) {
	::draw(b.label)
	print(str(b.pos.x))
	measure(b)
}

// Structural typing works across namespaces: any sig with `label str`.
sig labelled {
	label str
}

func measure(l labelled) int {
	return #l.label
}
