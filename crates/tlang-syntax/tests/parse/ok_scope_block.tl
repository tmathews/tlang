func main() {
	var x = 1
	{
		var y = 2
		defer done()
		use(x + y)
	}
	{}
}
