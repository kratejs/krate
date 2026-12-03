package build

import (
	"path/filepath"
	"strings"
	"sync"

	"github.com/evanw/esbuild/pkg/api"
)

// realpathImportsPlugin resolves the bare imports of a file inside
// node_modules from the file's real directory. esbuild keeps the symlink path
// of a file a tsconfig `paths` entry points at (`"pkg/*": ["node_modules/pkg/*"]`),
// and under pnpm's isolated layout that package's own dependencies only exist
// next to the real directory in the virtual store.
func realpathImportsPlugin() api.Plugin {
	return api.Plugin{
		Name: "krate-realpath-imports",
		Setup: func(pb api.PluginBuild) {
			var cache sync.Map
			realDir := func(dir string) string {
				if v, ok := cache.Load(dir); ok {
					return v.(string)
				}
				real := dir
				if r, err := filepath.EvalSymlinks(dir); err == nil {
					real = r
				}
				cache.Store(dir, real)
				return real
			}
			pb.OnResolve(api.OnResolveOptions{Filter: `^[^./]`}, func(args api.OnResolveArgs) (api.OnResolveResult, error) {
				if args.Namespace != "file" || args.ResolveDir == "" || !strings.Contains(filepath.ToSlash(args.ResolveDir), "/node_modules/") {
					return api.OnResolveResult{}, nil
				}
				real := realDir(args.ResolveDir)
				if real == args.ResolveDir {
					return api.OnResolveResult{}, nil
				}
				res := pb.Resolve(args.Path, api.ResolveOptions{Kind: args.Kind, ResolveDir: real, Importer: args.Importer, PluginData: args.PluginData})
				if len(res.Errors) > 0 || res.Path == "" {
					return api.OnResolveResult{}, nil
				}
				return api.OnResolveResult{Path: res.Path, External: res.External, Namespace: res.Namespace, PluginData: res.PluginData}, nil
			})
		},
	}
}
