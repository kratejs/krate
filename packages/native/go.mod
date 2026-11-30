module github.com/kratejs/krate/packages/native

go 1.26.1

// Report NTFS junctions as symlinks and follow them in filepath.EvalSymlinks,
// as Go did before 1.23. pnpm links node_modules with junctions on Windows;
// without this esbuild and path checks stop at the junction.
godebug (
	winsymlink=0
	winreadlinkvolume=0
)

require (
	github.com/ebitengine/purego v0.11.3
	github.com/evanw/esbuild v0.28.1
	golang.org/x/net v0.34.0
	modernc.org/libc v1.74.1
	modernc.org/libquickjs v0.12.10
	modernc.org/quickjs v0.21.1
)

require (
	golang.org/x/sys v0.48.0
	modernc.org/sqlite v1.55.0
)

require (
	github.com/dustin/go-humanize v1.0.1 // indirect
	github.com/google/uuid v1.6.0 // indirect
	github.com/mattn/go-isatty v0.0.20 // indirect
	github.com/ncruces/go-strftime v1.0.0 // indirect
	github.com/remyoudompheng/bigfft v0.0.0-20230129092748-24d4a6f8daec // indirect
	golang.org/x/text v0.40.0 // indirect
	modernc.org/mathutil v1.7.1 // indirect
	modernc.org/memory v1.11.0 // indirect
)
