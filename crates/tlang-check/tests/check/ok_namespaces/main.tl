// The root: bare names here are root names.
extern func print(s str)

sig vec2 {
	x float
	y float
}

func draw(s str) {
	print("root draw: " + s)
}

func main() {
	const b = ui::button(label: "OK", pos: vec2(x: 1.0))
	ui::draw(b)
	draw("bare is the root's")
	const a = ui::align.center
	print(str(ui::WIDTH) + str(a))
}
