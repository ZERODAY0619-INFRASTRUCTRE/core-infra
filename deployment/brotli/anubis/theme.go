package main

import "github.com/TecharoHQ/anubis/xess"

// The build sets this suffix from the stylesheet. Other assets keep their upstream cache keys.
var themeRevision string

func init() {
	xess.URL += "&theme=" + themeRevision
}
