module krate-shell-test-gohost

go 1.26.1

require github.com/kratejs/krate/packages/native v0.0.0

require (
	github.com/ebitengine/purego v0.11.3 // indirect
	golang.org/x/sys v0.48.0 // indirect
)

replace github.com/kratejs/krate/packages/native => ../../../../packages/native
