// Sig field types, one-line match arms and trailing comments line up in
// columns. A blank line starts a new column; a comment line doesn't.
sig thing {
  ..base
  name str
    // a comment between
  very_long_name [int]
  m [str: [int]] = [:]

  other func(int, float) bool
  f float = 1.5 +
            2.0
}

const A = 1 // one
const LONGER = 2     // two
const B = 3

const C = 4 // after a blank line

func g(x int) {
  match x {
    1, 2 { a() }   // small
    300 { b() }  // big
    // still the same column
    4 { b() }

    _ {
      c()
    }
    5 { d() }
  }
}
