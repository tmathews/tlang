enum dir { idle, left, right }

func m(d dir, n int, s str, v float) {
	match d {
		dir.left {}
	}
	match d {
		dir.left, dir.left {}
		_ {}
		dir.idle {}
	}
	match n {
		0 {}
	}
	match s {
		"a" {}
		1 {}
		_ {}
	}
	match v {
		_ {}
	}
}
