// Tasks: the type with and without a value, `ready` and `get`.
opaque sprite

extern func texture_load(path str) task sprite
extern func save_write(data str) task

sig loading {
	tex   task sprite
	save  task
	queue [task sprite]
	named [str: task [int]]
	after func(task sprite) task
}

func wait_all(l loading, extra task [sprite]) task {
	var t task sprite = l.tex
	if ready t && !ready l.save {
		const s = get t
		use(s)
	}
	get l.save
	const first = (get extra)[0]
	const n = #get extra
	for q in l.queue {
		use(get q)
	}
	defer get l.save
	return l.save
}
