package build

import (
	"github.com/evanw/esbuild/pkg/api"
)

// scrollIslandEntry is the island build of @krate/scroll. A "use client"
// component of a server-rendered page runs as a Preact island, where the
// Krate-source <SmoothScroll> cannot be compiled; @krate/scroll/island has
// the same lenis/react API rendered by Preact over the same engine (see
// packages/scroll/src/island).
const scrollIslandEntry = "@krate/scroll/island"

// scrollReactEntry is the build of @krate/scroll for real-React islands,
// rendered by the React that already ships there.
const scrollReactEntry = "@krate/scroll/react"

// scrollIslandPlugin points @krate/scroll at its island build in a Preact
// bundle (islands, client boundaries and their server render).
func scrollIslandPlugin() api.Plugin {
	return scrollEntryPlugin("krate-scroll-island", scrollIslandEntry)
}

// scrollRealReactPlugin points @krate/scroll at its React build in a
// real-React island.
func scrollRealReactPlugin() api.Plugin {
	return scrollEntryPlugin("krate-scroll-real-react", scrollReactEntry)
}

func scrollEntryPlugin(name, entry string) api.Plugin {
	return api.Plugin{
		Name: name,
		Setup: func(pb api.PluginBuild) {
			pb.OnResolve(api.OnResolveOptions{Filter: `^@krate/scroll$`}, func(args api.OnResolveArgs) (api.OnResolveResult, error) {
				r := pb.Resolve(entry, api.ResolveOptions{ResolveDir: args.ResolveDir, Kind: args.Kind, Importer: args.Importer})
				if len(r.Errors) > 0 {
					// An older @krate/scroll without this build: fall through to
					// the normal resolution (and its error, if any).
					return api.OnResolveResult{}, nil
				}
				return api.OnResolveResult{Path: r.Path, Namespace: r.Namespace, External: r.External, PluginData: r.PluginData}, nil
			})
		},
	}
}
