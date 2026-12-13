// Tasks no host made: an unassigned task is done, holding its type's
// default. (Tasks the host finishes are tested with a host, in
// `crates/tlang/tests/host_tasks.rs`.)
extern func print(s str)

sig vec2 {
	x float = 1.5
	y float
}

sig box {
	count  task int
	name   task str
	corner task vec2
	items  task [int]
	nested task task int
	saved  task
	later  [task int]
}

func total(tasks [task int]) int {
	var sum = 0
	for t in tasks {
		if ready t {
			sum += get t + 1
		}
	}
	return sum
}

func main() {
	const b = box()
	print(str(ready b.count) + " " + str(get b.count))
	print("[" + get b.name + "]")
	print(str((get b.corner).x))
	print(str(#get b.items))
	print(str(get get b.nested))
	print(str(ready b.saved))
	get b.saved

	// `get` gives the same object each time.
	const c = get b.corner
	c.y = 4.0
	print(str((get b.corner).y))
	assert get b.corner == c

	// Tasks are references: stored, passed and compared like sigs.
	b.later << b.count
	b.later << b.count
	print(str(total(b.later)))
	assert b.later[0] == b.count
	assert b.later[0] != get b.nested
	const other = box()
	assert other.count != b.count
}
