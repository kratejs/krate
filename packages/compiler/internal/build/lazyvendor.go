package build

import (
	"sort"
	"strconv"
	"strings"

	"github.com/kratejs/krate/packages/compiler/internal/irtree"
	"github.com/kratejs/krate/packages/compiler/internal/renderer"
)

// npm bindings of lazy() chunks.
//
// A lazy chunk is a file of its own, loaded after the page script, so the
// page script's vendor preamble (a closure) is out of its reach. Each chunk
// gets the bindings its code reads in one of two ways:
//
//   - A package only one chunk uses is bundled into that chunk. The page
//     script then ships without it and the browser fetches it with the chunk:
//     a lazy() component that renders a @krate/three <Canvas> takes three.js
//     and the engine with it.
//   - A binding the page script also reads, or that two chunks read, or whose
//     bundle shares a file with another bundle of the page, stays in the page
//     script, which publishes it for the chunks. A package is then one module
//     instance on the page, as it is without lazy().

// lazyVendorShare names the page script bindings its lazy chunks read.
type lazyVendorShare struct {
	key   string   // registry key the page script publishes them under
	names []string // local binding names, sorted
}

func (s *lazyVendorShare) has(local string) bool {
	if s == nil {
		return false
	}
	i := sort.SearchStrings(s.names, local)
	return i < len(s.names) && s.names[i] == local
}

// publishJS is the statement of the page script that publishes the shared
// bindings, run before any lazy chunk is loaded.
func (s *lazyVendorShare) publishJS() string {
	if s == nil || len(s.names) == 0 {
		return ""
	}
	fields := make([]string, len(s.names))
	for i, name := range s.names {
		fields[i] = name + ":" + name
	}
	return "(window." + vendorRegistry + "||(window." + vendorRegistry + "={}))[" + strconv.Quote(s.key) + "]={" + strings.Join(fields, ",") + "};\n"
}

// lazyChunkVendor gives each lazy chunk of a page the npm bindings its code
// reads. pageJS is the page script without its vendor preamble, pageKey names
// the page. It returns the chunks to write and, when chunks read bindings of
// the page script, the share to build the page script with
// (withVendorImportsFor).
func (b *Builder) lazyChunkVendor(pageJS string, chunks []renderer.LazyChunk, candidates []vendorImport, islands []irtree.ExternalComponent, shared bool, pageKey string) ([]renderer.LazyChunk, *lazyVendorShare, error) {
	if len(chunks) == 0 || len(candidates) == 0 {
		return chunks, nil, nil
	}
	chunkUsed := make([][]vendorImport, len(chunks))
	uses := map[string]int{} // number of chunks that read each local
	found := false
	for i, c := range chunks {
		used, err := usedVendorImports(candidates, islands, nil, c.JS)
		if err != nil {
			return nil, nil, err
		}
		chunkUsed[i] = used
		for _, u := range used {
			uses[u.Local]++
			found = true
		}
	}
	if !found {
		return chunks, nil, nil
	}
	pageUsed, err := usedVendorImports(candidates, islands, nil, pageJS)
	if err != nil {
		return nil, nil, err
	}
	inPage := map[string]bool{}
	for _, u := range pageUsed {
		inPage[u.Local] = true
	}
	// inline reports a binding bundled into a preamble (not read from a
	// shared vendor chunk, which is a global registry every script can read
	// once the page loaded it).
	inline := func(u vendorImport) bool {
		if !shared {
			return true
		}
		pkg, _ := b.sharedVendorFor(u.Resolved)
		return pkg == nil
	}

	// private[i] are the bindings bundled into chunk i.
	private := make([][]vendorImport, len(chunks))
	for i, used := range chunkUsed {
		for _, u := range used {
			if !inPage[u.Local] && uses[u.Local] == 1 && inline(u) {
				private[i] = append(private[i], u)
			}
		}
	}
	// A chunk bundle that holds a file another bundle of the page holds
	// would make a second instance of that module: its bindings move to the
	// page script, which changes the page bundle, so repeat until settled.
	promoted := map[string]vendorImport{}
	for {
		var page []vendorImport
		for _, u := range pageUsed {
			if inline(u) {
				page = append(page, u)
			}
		}
		for _, u := range promoted {
			page = append(page, u)
		}
		sort.Slice(page, func(i, j int) bool { return page[i].Local < page[j].Local })
		var pageInputs map[string]bool
		if len(page) > 0 {
			vb, err := b.vendorBundleOf(page)
			if err != nil {
				return nil, nil, err
			}
			pageInputs = vb.inputs
		}
		inputs := make([]map[string]bool, len(chunks))
		for i, used := range private {
			if len(used) == 0 {
				continue
			}
			vb, err := b.vendorBundleOf(used)
			if err != nil {
				return nil, nil, err
			}
			inputs[i] = vb.inputs
		}
		moved := false
		for i := range private {
			if len(private[i]) == 0 {
				continue
			}
			clash := sharesInput(inputs[i], pageInputs)
			for j := range private {
				clash = clash || (j != i && len(private[j]) > 0 && sharesInput(inputs[i], inputs[j]))
			}
			if !clash {
				continue
			}
			for _, u := range private[i] {
				promoted[u.Local] = u
			}
			moved = true
		}
		if !moved {
			break
		}
		for i := range private {
			kept := private[i][:0]
			for _, u := range private[i] {
				if _, gone := promoted[u.Local]; !gone {
					kept = append(kept, u)
				}
			}
			private[i] = kept
		}
	}

	share := &lazyVendorShare{key: "lazy:" + hashContent([]byte(pageKey))}
	out := make([]renderer.LazyChunk, len(chunks))
	for i, c := range chunks {
		out[i] = c
		if len(chunkUsed[i]) == 0 {
			continue
		}
		own := map[string]bool{}
		for _, u := range private[i] {
			own[u.Local] = true
		}
		pre := ""
		var names []string
		if len(private[i]) > 0 {
			vb, err := b.vendorBundleOf(private[i])
			if err != nil {
				return nil, nil, err
			}
			pre = vb.js + "\n"
		}
		for _, u := range chunkUsed[i] {
			if own[u.Local] {
				names = append(names, u.Local+"=__krateVendor["+strconv.Quote(u.Local)+"]")
				continue
			}
			names = append(names, u.Local+"=__krateShared."+u.Local)
			if !share.has(u.Local) {
				share.names = append(share.names, u.Local)
				sort.Strings(share.names)
			}
		}
		if len(own) < len(chunkUsed[i]) {
			pre += "var __krateShared=window." + vendorRegistry + "[" + strconv.Quote(share.key) + "];\n"
		}
		out[i].JS = "(function(){\n" + pre + "var " + strings.Join(names, ",") + ";\n" + c.JS + "})();\n"
	}
	if len(share.names) == 0 {
		share = nil
	}
	return out, share, nil
}

// sharesInput reports whether two vendor bundles hold a file in common.
func sharesInput(a, b map[string]bool) bool {
	if len(a) > len(b) {
		a, b = b, a
	}
	for f := range a {
		if b[f] {
			return true
		}
	}
	return false
}
