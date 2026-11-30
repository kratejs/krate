package build

import "strings"

// innerResolve is the PluginData of a resolve a plugin makes from its own
// OnResolve callback (pb.Resolve of the same import, to see where esbuild
// puts it). That inner resolve runs every plugin again, and another plugin
// that resolves again from there must not drop the mark of the first one:
// with one private marker each, two such plugins overwrite each other's and
// resolve each other forever. The mark lists every plugin of the chain, so
// each one passes a resolve it already made, whichever plugin asked last.
type innerResolve struct {
	by string // plugin names, each followed by "\x00"
}

// resolvedBy reports whether data is an inner resolve the named plugin made,
// directly or further up the chain.
func resolvedBy(data any, plugin string) bool {
	m, ok := data.(innerResolve)
	return ok && strings.Contains("\x00"+m.by, "\x00"+plugin+"\x00")
}

// innerResolveBy is the PluginData for an inner resolve the named plugin
// makes while handling an import whose own plugin data is data: the plugins
// already in the chain stay in it.
func innerResolveBy(data any, plugin string) innerResolve {
	m, _ := data.(innerResolve)
	if resolvedBy(m, plugin) {
		return m
	}
	return innerResolve{by: m.by + plugin + "\x00"}
}
