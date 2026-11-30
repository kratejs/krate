module github.com/kratejs/krate/packages/compiler

go 1.26.1

// Report NTFS junctions as symlinks and follow them in filepath.EvalSymlinks,
// as Go did before 1.23. pnpm links node_modules with junctions on Windows;
// without this esbuild and path checks stop at the junction.
godebug (
	winsymlink=0
	winreadlinkvolume=0
)

require (
	github.com/alecthomas/chroma/v2 v2.27.0
	github.com/andybalholm/brotli v1.2.6
	github.com/dlclark/regexp2/v2 v2.2.1
	github.com/evanw/esbuild v0.28.1
	github.com/fsnotify/fsnotify v1.9.0
	github.com/google/rpmpack v0.7.1
	github.com/hashicorp/go-hclog v0.14.1
	github.com/hashicorp/go-plugin v1.6.3
	github.com/klauspost/compress v1.18.0
	github.com/kratejs/krate/packages/native v0.0.0
	github.com/mattn/go-isatty v0.0.20
	github.com/skrashevich/go-webp v0.1.0
	github.com/tetratelabs/wazero v1.12.0
	github.com/yuin/goldmark v1.8.6
	golang.org/x/image v0.44.0
	golang.org/x/net v0.34.0
	golang.org/x/text v0.40.0
)

require (
	github.com/cavaliergopher/cpio v1.0.1 // indirect
	github.com/dustin/go-humanize v1.0.1 // indirect
	github.com/fatih/color v1.7.0 // indirect
	github.com/golang/protobuf v1.5.3 // indirect
	github.com/google/uuid v1.6.0 // indirect
	github.com/hashicorp/yamux v0.1.1 // indirect
	github.com/klauspost/pgzip v1.2.6 // indirect
	github.com/mattn/go-colorable v0.1.4 // indirect
	github.com/ncruces/go-strftime v1.0.0 // indirect
	github.com/oklog/run v1.0.0 // indirect
	github.com/remyoudompheng/bigfft v0.0.0-20230129092748-24d4a6f8daec // indirect
	github.com/ulikunitz/xz v0.5.12 // indirect
	golang.org/x/sys v0.48.0 // indirect
	google.golang.org/genproto/googleapis/rpc v0.0.0-20230711160842-782d3b101e98 // indirect
	google.golang.org/grpc v1.58.3 // indirect
	google.golang.org/protobuf v1.36.1 // indirect
	gopkg.in/yaml.v3 v3.0.1 // indirect
	modernc.org/libc v1.74.1 // indirect
	modernc.org/libquickjs v0.12.10 // indirect
	modernc.org/mathutil v1.7.1 // indirect
	modernc.org/memory v1.11.0 // indirect
	modernc.org/quickjs v0.21.1 // indirect
)

replace github.com/kratejs/krate/packages/native => ../native
