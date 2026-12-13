extern func print(s str)

// Floats are 64-bit: an hour of 60 fps frames adds up to an hour. (With
// 32-bit floats it came to 3597.2 seconds.)
func main() {
	const dt = 1.0 / 60.0
	var elapsed = 0.0
	for _ in 0..60 * 60 * 60 {
		elapsed += dt
	}
	print("an hour of frames: " + str(int(elapsed + 0.5)) + " s")
	print("error under a microsecond: " + str(elapsed - 3600.0 < 0.000001 && 3600.0 - elapsed < 0.000001))
	print(str(0.1 + 0.2))
	print(str(1e300 * 10.0))
}
