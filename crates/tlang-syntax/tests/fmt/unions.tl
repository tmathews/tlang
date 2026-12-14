union thing {door,spawn,  slime}
union actor { ..thing,hero }

func f(t thing) {
	match t {
		door d { go(d.to) }
		slime s{ s.x+=1 }
		_ {}
	}
	if t is   door d {
		go(d.to)
	}
}
