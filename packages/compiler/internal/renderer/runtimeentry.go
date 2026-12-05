package renderer

import "strings"

// Runtime entry points.
//
// A page script probes for the runtime functions it calls between and around
// its component scopes, so that it also runs against a runtime package that
// predates one of them. A production build knows which runtime it ships: when
// that runtime exports all of these names, every probe is true on every page
// that can run the script (the page's document loads the runtime chunk first,
// on a full load and on a soft navigation alike), and the script calls them
// directly (EmitResult.StaticRuntime).

// PageScriptCoreExports are the probed names the runtime core must export.
var PageScriptCoreExports = []string{
	"krateEnterScope", "krateLeaveScope", "krateMount", "krateMountFields",
	"krateMountPortals", "krateOwner", "krateRefsFlush", "krateRefsHold",
}

// PageScriptRouterExports are the probed names the router must export.
var PageScriptRouterExports = []string{"reinitRouter"}

// entryCall is a page-script statement calling a runtime entry point: direct
// when the shipped runtime is known to define it, else the probing form.
func entryCall(static bool, direct, probing string) string {
	if static {
		return direct + "\n"
	}
	return probing + "\n"
}

// ownerAliases declares the names component scopes call the effect owner
// entry points by. A probing script declares both with fallbacks; a static
// one declares krateMount's only when code calls it.
func ownerAliases(static, mounts bool) string {
	if !static {
		return "var __ko=typeof krateOwner==='function'?krateOwner:function(){};\n" +
			"var __km=typeof krateMount==='function'?krateMount:function(i,p,c,s,f){f();};\n"
	}
	if !mounts {
		return "var __ko=krateOwner;\n"
	}
	return "var __ko=krateOwner;\nvar __km=krateMount;\n"
}

// lazyChunkPrelude declares the effect-owner helpers the page script
// declares, since the component scopes in the chunk code call them.
func lazyChunkPrelude(static bool, code string) string {
	return ownerPrelude + ownerAliases(static, strings.Contains(code, "__km("))
}
