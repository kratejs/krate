package build

import (
	"github.com/evanw/esbuild/pkg/api"
)

// motionIslandEntry is the island build of @krate/motion. A "use client"
// component of a server-rendered page runs as a Preact island, where the
// compiler's rewrite of <motion.div> into plain elements does not apply;
// @krate/motion/island has the same motion/react API rendered by Preact over
// the same engine (see packages/motion/src/island).
const motionIslandEntry = "@krate/motion/island"

// motionIslandPlugin points @krate/motion at its island build in a Preact
// bundle (islands, client boundaries and their server render).
func motionIslandPlugin() api.Plugin {
	return api.Plugin{
		Name: "krate-motion-island",
		Setup: func(pb api.PluginBuild) {
			pb.OnResolve(api.OnResolveOptions{Filter: `^@krate/motion$`}, func(args api.OnResolveArgs) (api.OnResolveResult, error) {
				r := pb.Resolve(motionIslandEntry, api.ResolveOptions{ResolveDir: args.ResolveDir, Kind: args.Kind, Importer: args.Importer})
				if len(r.Errors) > 0 {
					// An older @krate/motion without an island build: fall
					// through to the normal resolution (and its error, if any).
					return api.OnResolveResult{}, nil
				}
				return api.OnResolveResult{Path: r.Path, Namespace: r.Namespace, External: r.External, PluginData: r.PluginData}, nil
			})
		},
	}
}

// motionRealReactPlugin resolves @krate/motion to motion/react (or
// framer-motion) in a real-React island: React already ships there and
// Motion renders the same API. Without either installed the build says what
// to do.
func motionRealReactPlugin() api.Plugin {
	return api.Plugin{
		Name: "krate-motion-real-react",
		Setup: func(pb api.PluginBuild) {
			pb.OnResolve(api.OnResolveOptions{Filter: `^@krate/motion$`}, func(args api.OnResolveArgs) (api.OnResolveResult, error) {
				for _, target := range []string{"motion/react", "framer-motion"} {
					r := pb.Resolve(target, api.ResolveOptions{ResolveDir: args.ResolveDir, Kind: args.Kind, Importer: args.Importer})
					if len(r.Errors) == 0 {
						return api.OnResolveResult{Path: r.Path, Namespace: r.Namespace, External: r.External, PluginData: r.PluginData}, nil
					}
				}
				return api.OnResolveResult{Errors: []api.Message{{
					Text:  "@krate/motion is imported by a real-React island (a module that uses a React reconciler library renders it), where it runs as motion/react, which is not installed",
					Notes: []api.Note{{Text: "install motion (keep it after `krate migrate nextjs`), or render the animated component outside the real-React island"}},
				}}}, nil
			})
		},
	}
}
