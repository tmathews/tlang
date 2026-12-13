// Constructing a node would build another node, forever.
sig node {
	value int
	kids  [node] = [node()]
}

sig a {
	b [b] = [b()]
}

sig b {
	a a
}

// Fine: the default list starts empty.
sig tree {
	kids [tree]
}
