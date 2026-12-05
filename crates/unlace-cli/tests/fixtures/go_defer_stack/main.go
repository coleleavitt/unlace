package main

import (
	"os"
	"sync"
)

var mu sync.Mutex

//go:noinline
func cleanup(n int) { os.Stdout.WriteString("cleanup\n") }

// work registers two defers; built with -gcflags=-N they use runtime.deferprocStack.
//
//go:noinline
func work(n int) int {
	mu.Lock()
	defer mu.Unlock()
	defer cleanup(n)
	if n > 3 {
		return n * 2
	}
	return n + 1
}

func main() { os.Exit(work(len(os.Args))) }
