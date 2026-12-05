package main

type point struct{ X, Y int }

var Sink any

//go:noinline
func lookup(m map[string]point, k string) point { return m[k] }

//go:noinline
func store(m map[string]point, k string, p point) { m[k] = p }

//go:noinline
func count(m map[uint32]int64, k uint32) int64 { return m[k] }

//go:noinline
func fill(p *[4]int) {
	for i := range p {
		p[i] = i * i
	}
}

//go:noinline
func local() int {
	var a [4]int
	fill(&a)
	return a[3]
}

func main() {
	m := map[string]point{"a": {1, 2}}
	store(m, "b", point{3, 4})
	n := map[uint32]int64{7: 9}
	Sink = []any{lookup(m, "a"), count(n, 7), local()}
}
