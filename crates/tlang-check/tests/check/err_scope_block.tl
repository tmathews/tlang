// A nested block's names end with it.
func leak() int {
	{
		var y = 2
	}
	return y
}

// A block that always returns counts as returning.
func returns(n int) int {
	{
		return n
	}
}

// The same name can be declared again once the block has closed.
func again() {
	{
		var y = 1
	}
	var y = 2
}
