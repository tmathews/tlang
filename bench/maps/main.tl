// A map keyed by small ints: setting, testing and reading keys.
extern func print(s str)

func main() {
	var m [int: int] = [:]
	for i in 0..4000000 {
		m[i % 50000] = i
	}
	var hits = 0
	for i in 0..12000000 {
		if i in m {
			hits += m[i]
		}
	}
	print(str(hits))
}
