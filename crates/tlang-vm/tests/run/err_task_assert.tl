// A task in a failed assertion shows what it holds.
sig box {
	saved task
}

func main() {
	const b = box()
	assert b.saved == box().saved
}
