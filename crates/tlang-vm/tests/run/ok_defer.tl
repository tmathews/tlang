extern func print(s str)

sig panel {
	name   str
	hidden bool
	items  [int]
	depth  int
}

func push(p panel, what str) {
	p.depth += 1
	print("push " + what + " (" + str(p.depth) + ")")
}

func pop(p panel, what str) {
	print("pop " + what + " (" + str(p.depth) + ")")
	p.depth -= 1
}

// Every exit runs the deferred code, newest first; an exit before the
// `defer` doesn't.
func draw(p panel) int {
	if p.name == "" {
		return -1
	}
	push(p, "clip")
	defer pop(p, "clip")
	if p.hidden {
		print("hidden")
		return 0
	}
	var drawn = 0
	for item in p.items {
		push(p, "item " + str(item))
		defer pop(p, "item " + str(item))
		if item == 2 {
			continue
		}
		if item == 4 {
			break
		}
		print("draw " + str(item))
		drawn += 1
	}
	return drawn
}

// The return value is worked out before deferred code runs.
func returned(p panel) int {
	p.depth = 1
	defer p.depth = 100
	return p.depth
}

// Evaluated at exit; a const captures the value at the defer.
func capture() {
	var n = 1
	const saved = n
	defer print("n at exit: " + str(n) + ", saved: " + str(saved))
	n = 2
}

// Block-scoped: runs at the end of the `if` and of each loop pass.
func scoped() {
	if true {
		defer print("end of if")
		print("in if")
	}
	for i in 0..2 {
		defer print("end of pass " + str(i))
		print("pass " + str(i))
	}
	print("after loop")
}

// A deferred block can hold loops of its own, and defers of its own.
func nested() {
	defer {
		defer print("inner defer")
		for i in 0..5 {
			if i == 2 {
				break
			}
			print("deferred loop " + str(i))
		}
	}
	print("body")
}

// Several exits through several levels at once.
func deep(stop int) {
	defer print("outer")
	for i in 0..3 {
		defer print("pass " + str(i) + " done")
		if true {
			defer print("if done")
			if i == stop {
				return
			}
		}
	}
	print("finished")
}

func main() {
	const p = panel(name: "main", items: [1, 2, 3, 4, 5])
	print("drew " + str(draw(p)) + ", depth " + str(p.depth))
	print("hidden: " + str(draw(panel(name: "h", hidden: true))))
	print("unnamed: " + str(draw(panel())))
	print("returned " + str(returned(p)) + ", depth now " + str(p.depth))
	capture()
	scoped()
	nested()
	deep(1)
	deep(-1)
}
