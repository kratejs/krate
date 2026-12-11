package renderer

import (
	"strconv"
	"strings"

	"github.com/kratejs/krate/packages/compiler/internal/htmlspec"
	"github.com/kratejs/krate/packages/compiler/internal/irtree"
)

// HydrationBootstrapJS is the shared hydration infrastructure appended to the
// runtime chunk instead of being emitted into every page's JS. It defines the
// slot lookup helpers, the XSS sanitizer, and the compact binding helpers
// (kbind*) that per-page hydration scripts call.
// It runs once per page load. On SPA navigation the router swaps in the new
// page's DOM and re-runs that page's hydration script, which calls
// refreshSlots() to rebuild the comment-marker cache against the new DOM.
const HydrationBootstrapJS = `
window.__krateErrs=[];
window.__krateModule=function(k,f){var m=window.__krate_mod||(window.__krate_mod={});if(!Object.prototype.hasOwnProperty.call(m,k))m[k]=f();return m[k];};
window.__krate_props={};
window.__krate_c=window.__krate_c||{};
window.__ku=function(k,a){var f=window.__krate_c[k];if(typeof f!=='function')throw new Error('krate: shared hydration code '+k+' is not loaded');return f(a);};
window.$esc=function(v){var d=document.createElement('div');d.textContent=v;return d.innerHTML};
window.__krateLog=function(e){try{window.__krateErrs.push(String((e&&e.stack)||(e&&e.message)||e));}catch(_){}try{console.error(e);}catch(_){}};
window.__safe=function(fn,n){try{return fn();}catch(e){if(window.__krateOnError&&window.__krateOnError(e,n))return null;__krateLog(e);return null;}};
window.__krateScopeErr=function(e){if(e&&e.thenable&&typeof e.thenable.then==='function')throw e;if(window.__krateOnError&&window.__krateOnError(e))return;__krateLog(e);};
window.__krateFx=function(n,f){return function(){try{return f();}catch(e){if(n&&n.isConnected===false){__krateLog(e);return;}throw e;}};};
(function(){
var __root=document.getElementById('root')||document.body;
var __cache=new Map();
var __tpls=new Map();
function __dec(v){try{return decodeURIComponent(v);}catch(e){return v;}}
function scanIn(r){var w=document.createTreeWalker(r,NodeFilter.SHOW_COMMENT,null,false);while(w.nextNode()){var v=w.currentNode.nodeValue;if(v.indexOf('k:')===0)__cache.set(__dec(v.slice(2)),w.currentNode);}}
function __portalRoots(){var r=[__root];__tpls.forEach(function(t){r.push(t.content);});return r;}
function scan(){__cache.clear();__tpls.clear();if(typeof krateCondReset==='function')krateCondReset();if(typeof kratePortalReset==='function')kratePortalReset();scanIn(__root);var ts=__root.querySelectorAll('template[data-kc]');for(var i=0;i<ts.length;i++){__tpls.set(ts[i].getAttribute('data-kc'),ts[i]);scanIn(ts[i].content);}if(typeof kratePortalScan==='function')kratePortalScan(__portalRoots(),scanIn);}
scan();
window.findSlot=function(id){var q='[data-k="k:'+id+'"]';var el=__root.querySelector(q);if(el)return el;var c=__cache.get(id);if(c)return c;var found=null;__tpls.forEach(function(t){if(!found)found=t.content.querySelector(q);});if(!found&&typeof krateCondDetached==='function'){var ds=krateCondDetached();for(var i=0;i<ds.length&&!found;i++)found=ds[i].querySelector(q);}if(!found&&typeof kratePortalFind==='function'){var pr=__portalRoots();if(typeof krateCondDetached==='function')pr=pr.concat(krateCondDetached());found=kratePortalFind(q,pr);}if(!found&&document.head)found=document.head.querySelector(q);return found;};
window.refreshSlots=scan;
window.kbindText=function(id,get){var n=findSlot(id);if(!n)return;__safe(function(){createEffect(__krateFx(n,function(){var v=get();if(v==null||v===false||v===true)v='';if(n.nextSibling&&n.nextSibling.nodeType===3){n.nextSibling.textContent=String(v);}else{var t=document.createTextNode(String(v));n.parentNode.insertBefore(t,n.nextSibling);}}));},n);};
window.kbindContent=function(id,get){var n=findSlot(id);if(!n)return;var __first=true;__safe(function(){createEffect(__krateFx(n,function(){var v=get();if(__first){__first=false;if(typeof krateSlotReplaced==='function')krateSlotReplaced(id);}var _fa=document.activeElement,_fid=_fa&&_fa!==document.body&&_fa.id&&n.parentNode&&n.parentNode.contains(_fa)?_fa.id:null;while(n.nextSibling&&!(n.nextSibling.nodeType===8&&n.nextSibling.nodeValue==='/k:'+n.nodeValue.slice(2))){var _d=n.nextSibling;n.parentNode.removeChild(_d);if(typeof disposeNode==='function')disposeNode(_d);}var __t=function(x){return x==null||x===false||x===true?'':(typeof x==='string'||typeof x==='number'||typeof x==='bigint')?document.createTextNode(String(x)):x;};if(Array.isArray(v)){var ref=n.nextSibling;for(var i=0;i<v.length;i++){var _e=__t(v[i]);if(_e!=='')n.parentNode.insertBefore(_e,ref);}}else{v=__t(v);if(v==='')v=document.createTextNode('');n.parentNode.insertBefore(v,n.nextSibling);}if(_fid&&!_fa.isConnected){var _fn=document.getElementById(_fid);if(_fn&&_fn.focus)_fn.focus();}}));},n);};
window.kbindList=function(id,src,key,render,mode){var n=findSlot(id);if(!n||n.nodeType!==8||typeof krateBindList!=='function')return;__safe(function(){krateBindList(n,src,key,render,mode);});};
window.kbindCond=function(id,get){var n=findSlot(id);if(!n)return;var t=__tpls.get(id)||null;__safe(function(){createEffect(__krateFx(n,function(){var s=!!get();var ca=typeof krateCondActivity==='function'?krateCondActivity:null;if(window.__krateCondPre)window.__krateCondPre(id,s);if(ca&&!s)ca(id,'a');krateCondSwap(n,s,t);if(ca&&s)ca(id,'c');if(window.__krateCondPost)window.__krateCondPost(id,s);}));},n);};
window.kbindActivity=function(id,get){var n=findSlot(id);if(!n)return;var w=n.nextSibling;while(w&&w.nodeType!==1)w=w.nextSibling;if(!w)return;__safe(function(){createEffect(__krateFx(n,function(){var s=!!get();var ca=typeof krateCondActivity==='function'?krateCondActivity:null;w.style.display=s?'contents':'none';if(ca)ca(id,s?'c':'a');}));},n);};
window.kbindTextContent=function(id,get){var n=findSlot(id);if(!n)return;__safe(function(){createEffect(__krateFx(n,function(){var v=get();n.textContent=v==null||typeof v==='boolean'?'':String(v);}));},n);};
window.kbindAttr=function(id,attr,get){var n=findSlot(id);if(!n)return;var ad=/^(aria|data)-/.test(attr);__safe(function(){createEffect(__krateFx(n,function(){var v=get();if(n.localName.indexOf('-')>0&&attr!=='class'&&attr!=='style'&&typeof krateCustomProp==='function'&&krateCustomProp(n,attr,v))return;if(v==null||(v===false&&!ad))n.removeAttribute(attr);else if(v===true&&!ad)n.setAttribute(attr,'');else if(attr==='style'&&typeof v==='object'){if(typeof krateApplyStyle==='function')krateApplyStyle(n,v);else{n.removeAttribute('style');Object.assign(n.style,v);}}else n.setAttribute(attr,krateSanitizeAttr(attr,String(v)));}));},n);};
window.kbindInnerHTML=function(id,get){var n=findSlot(id);if(!n)return;__safe(function(){createEffect(__krateFx(n,function(){var v=get();v=v==null?'':String(v);if(n.innerHTML!==v)n.innerHTML=v;}));},n);};
window.kbindSpread=function(id,get){var n=findSlot(id);if(n)__safe(function(){krateSpread(n,get);},n);};
window.kbindProp=function(id,attr,get){var n=findSlot(id);if(n)__safe(function(){krateControl(n,attr,get);},n);};
window.kbindHandler=function(id,prop,fn){if(typeof fn!=='function')return;var n=findSlot(id);if(n)__safe(function(){krateOn(n,prop,fn);},n);};
window.kbindEvent=function(id,ev,fn,capture){var n=findSlot(id);if(n)__safe(function(){n.addEventListener(ev,fn,!!capture);if(typeof window.onCleanup==='function')window.onCleanup(function(){n.removeEventListener(ev,fn,!!capture);});},n);};
window.kbindRef=function(id,get,set){var n=findSlot(id);if(n)__safe(function(){krateBindRef(n,get,set);},n);};
})();
`

// GenerateNewHydrationJS produces per-component scoped hydration code.
// The shared infrastructure (findSlot, __safe, $esc, kbind* helpers) lives in
// the runtime chunk (HydrationBootstrapJS); this only emits the page-specific
// signal declarations and compact binding calls, so pages with no client
// signatures produce no JavaScript at all.
func GenerateNewHydrationJS(result *EmitResult) string {
	hasWork := false
	for _, sig := range result.Signatures {
		if sig.Tier != irtree.TierClient {
			continue
		}
		if len(sig.Signals) > 0 || len(sig.Handlers) > 0 || len(sig.Effects) > 0 ||
			len(sig.Memos) > 0 || len(sig.ExtraVars) > 0 || len(sig.PreSignalVars) > 0 ||
			len(sig.SlotBindings) > 0 || len(sig.AttrBindings) > 0 || len(sig.RefBindings) > 0 ||
			len(sig.IslandBoot) > 0 || sig.Lazy {
			hasWork = true
			break
		}
	}
	if !hasWork && !result.HasLinks && result.IslandBootJS == "" && !strings.Contains(result.HTML, "data-krate-portal") {
		return ""
	}

	var b strings.Builder
	b.WriteString("(function(){\n")
	// Rebuild the comment-marker cache against the current DOM (fresh page
	// load or SPA navigation).
	b.WriteString("refreshSlots();\n")
	if result.DevInspect {
		b.WriteString(devRegisterJS)
	}
	for _, decl := range result.SharedModuleVars {
		b.WriteString(decl)
		b.WriteString(";\n")
	}
	static := result.StaticRuntime
	b.WriteString(entryCall(static, "krateRefsHold();", "if(typeof krateRefsHold==='function')krateRefsHold();"))

	// Component functions needed by dynamic list slots. Without these the
	// runtime `h(Component, props)` call in a list binding would throw
	// ReferenceError when the list re-renders.
	// A component already declared above with the module state it reads is
	// not declared again.
	declared := map[string]bool{}
	for _, decl := range result.SharedModuleVars {
		if m := sharedVarNameRe.FindStringSubmatch(decl); m != nil && m[2] != "" {
			declared[m[2]] = true
		}
	}
	var listFns strings.Builder
	for _, fn := range result.ListComponents {
		if declared[fn.Name] {
			continue
		}
		js := irtree.RenderComponentFnJS(fn)
		if js != "" {
			listFns.WriteString(js)
			listFns.WriteString("\n")
		}
	}
	b.WriteString(listFns.String())
	// Module setup code (`extend(...)`) runs before any component scope.
	if len(result.ModuleInit) > 0 {
		b.WriteString("(function(){\n")
		for _, s := range result.ModuleInit {
			b.WriteString(s)
			b.WriteString("\n")
		}
		b.WriteString("})();\n")
	}

	// Per-component scoped IIFEs. Pages with class components register each
	// scope with the owner tree instead (see owner_emit.go).
	owned := needsOwnerTree(result.Signatures)
	present := map[irtree.SlotID]bool{}
	if owned {
		b.WriteString(ownerPrelude)
	}
	// React effects need component boundaries (ordering, unmount, hidden
	// branches); declare an owner per component when any component has them.
	owners := pageNeedsOwners(result)
	// Each scope's span is recorded so suspending and lazy components can be
	// rewritten afterwards (see suspense.go).
	var spans []sigSpan
	blockers := RouteScopeBlockers(result.Signatures)
	plan := planPropsRegs(result)
	bodies := make([]string, len(result.Signatures))
	for i, sig := range result.Signatures {
		if sig.Tier == irtree.TierClient {
			render := plan.render(sig)
			if dead := deadDecls(result, sig, render); len(dead) > 0 {
				live := render
				render = func(v string) string {
					if dead[v] {
						return ""
					}
					return live(v)
				}
			}
			var body strings.Builder
			writeScopeBody(&body, result, sig, render, true)
			bodies[i] = body.String()
		}
	}
	skip := emptyScopes(result.Signatures, bodies, owned, owners)
	result.SharedScopes = nil
	if result.Share != nil && !owned {
		shareBodies(result, bodies, skip)
	}
	if owners {
		b.WriteString(ownerAliases(static, !owned && anyScopeRemounts(result.Signatures, skip)))
	}
	emitted := 0
	for i := range result.Signatures {
		sig := result.Signatures[i]
		if sig.Tier != irtree.TierClient || skip[i] {
			continue
		}
		emitted++
		scoped := routeScoped(sig, blockers)
		if scoped {
			b.WriteString(routeScopeOpen(static, sig.RouteScope))
		}
		spanStart := b.Len()
		// Label each scope with its component so the readable dev output can be
		// traced back to a source component. Stripped by minification in prod.
		b.WriteString("// component ")
		b.WriteString(string(sig.ComponentID))
		// A component inside a conditional branch is remountable: its scope is
		// a function the runtime runs on every mount (fresh state, bindings
		// and effects) and skips while the branch is hidden. On pages using the
		// class/boundary owner tree, that tree mounts and unmounts the scope
		// (with the same fresh-state semantics) and the effects owner is
		// declared inside it.
		remountable := owners && hasRemountCond(sig.Conds) && !owned
		switch {
		case owned:
			b.WriteString("\n")
			b.WriteString(ownerOpen(sig, present))
			present[sig.ComponentID] = true
			if owners {
				writeOwnerDecl(&b, sig, "__ko")
				b.WriteString(");\n")
			}
		case remountable:
			b.WriteString("\n")
			writeOwnerDecl(&b, sig, "__km")
			b.WriteString(",function(){\n")
		default:
			b.WriteString("\n(function(){\n")
			if owners {
				writeOwnerDecl(&b, sig, "__ko")
				b.WriteString(");\n")
			}
		}
		// One failing component must not stop the scopes after it, or the
		// router. Suspense signals pass through to the boundary run.
		b.WriteString("try{\n")
		if result.DevInspect {
			b.WriteString("var __kdt=performance.now();\n")
		}
		b.WriteString(bodies[i])
		if result.DevInspect {
			b.WriteString(devRegisterCall(sig))
		}
		b.WriteString("}catch(e){__krateScopeErr(e);}\n")
		if owned || remountable {
			b.WriteString("});\n")
		} else {
			b.WriteString("})();\n")
		}
		spans = append(spans, sigSpan{sig: &result.Signatures[i], start: spanStart, end: b.Len()})
		if scoped {
			b.WriteString(routeScopeClose(static))
		}
	}
	if owners {
		b.WriteString("__ko(null);\n")
	}
	// Every scope folded away (its locals were dead): nothing to hydrate.
	if emitted == 0 && !owners && !result.HasLinks && result.IslandBootJS == "" &&
		len(result.ModuleInit) == 0 && len(result.SharedModuleVars) == 0 && len(result.ListComponents) == 0 &&
		!strings.Contains(result.HTML, "data-krate-portal") {
		return ""
	}

	// Publish page-scope signal values for external React islands. This runs
	// inside the page IIFE so the signal getters are in scope.
	if result.IslandBootJS != "" {
		b.WriteString(result.IslandBootJS)
		if !strings.HasSuffix(result.IslandBootJS, "\n") {
			b.WriteByte('\n')
		}
	}

	// Portals move into their containers once every binding (including those
	// inside portal content) is installed.
	b.WriteString(entryCall(static, "krateMountPortals();", "if(window.krateMountPortals)window.krateMountPortals();"))

	// Router
	// Hydration refs attach once every component has bound its DOM.
	b.WriteString(entryCall(static, "krateRefsFlush();", "if(typeof krateRefsFlush==='function')krateRefsFlush();"))
	// Text inputs get React's mount-time caret (at the end of the value).
	const fields = "krateMountFields(document.getElementById('root')||document.body);"
	b.WriteString(entryCall(static, fields, "if(typeof krateMountFields==='function')"+fields))
	b.WriteString(entryCall(static, "reinitRouter();", "if(typeof reinitRouter==='function'){reinitRouter();}else if(typeof initRouter==='function'){initRouter();}"))

	b.WriteString("})();\n")

	return dropUnusedPureVars(finishSuspenseHydration(result, b.String(), spans, listFns.String()))
}

// emptyScopes marks the client scopes the page script can leave out: scopes
// with no statements. Without effect owners such a scope does nothing. With
// them (pageNeedsOwners) it only declares an owner (krateOwner) holding no
// effects or bindings; that owner matters only as the parent of other scopes'
// owners, so it is kept when an emitted scope names it as parent, unless it
// is a top-level owner with no conditional branch or list slot whose children
// share its route scope (they behave the same as children of the root owner).
// Nothing else looks owners up by id. Pages with the class/boundary owner
// tree, lazy and boundary scopes keep every scope (their rewrites expect it).
func emptyScopes(sigs []irtree.ComponentSignature, bodies []string, owned, owners bool) map[int]bool {
	if owned {
		return nil
	}
	skip := map[int]bool{}
	for i, sig := range sigs {
		if sig.Tier == irtree.TierClient && bodies[i] == "" && !sig.Lazy && sig.Boundary == "" {
			skip[i] = true
		}
	}
	if !owners {
		return skip
	}
	// A parent of a kept scope is kept; repeat until nothing changes.
	for changed := len(skip) > 0; changed; {
		changed = false
		for i := range skip {
			parent := sigs[i]
			transparent := parent.ParentID == "" && len(parent.Conds) == 0 && parent.ListSlot == ""
			for j, child := range sigs {
				if child.Tier != irtree.TierClient || skip[j] || child.ParentID != parent.ComponentID {
					continue
				}
				if !transparent || child.RouteScope != parent.RouteScope {
					delete(skip, i)
					changed = true
					break
				}
			}
		}
	}
	return skip
}

// deadDecls returns the side-effect-free declarations of sig's scope
// (sig.PureDecls, and an empty `var props={}` binding) that no other code in
// the scope references, so leaving them out changes nothing. Dropping one
// can leave another unreferenced (a helper only a dropped helper called), so
// it repeats until nothing changes. A scope that calls eval keeps everything.
func deadDecls(result *EmitResult, sig irtree.ComponentSignature, render func(string) string) map[string]bool {
	pure := make(map[string]string, len(sig.PureDecls)+1)
	for js, name := range sig.PureDecls {
		pure[js] = name
	}
	for _, ev := range sig.ExtraVars {
		if strings.HasPrefix(ev, "var props=__krate_props[") && render(ev) == "var props={}" {
			pure[ev] = "props"
		}
	}
	// Declarations marked pure (build-time data, plain reads) too, so a scope
	// left with nothing else is not emitted.
	for _, list := range [][]string{sig.ExtraVars, sig.PreSignalVars} {
		for _, ev := range list {
			if rest, ok := strings.CutPrefix(ev, irtree.PureVarBegin); ok {
				if m := pureVarNameRe.FindStringSubmatch(rest); m != nil {
					pure[ev] = m[1]
				}
			}
		}
	}
	if len(pure) == 0 {
		return nil
	}
	own := make(map[string]int, len(pure))
	for js, name := range pure {
		irtree.ScanJSIdentsAt(render(js), func(n string, _ int) {
			if n == name {
				own[js]++
			}
		})
	}
	dead := map[string]bool{}
	for {
		var body strings.Builder
		writeScopeBody(&body, result, sig, func(v string) string {
			if dead[v] {
				return ""
			}
			return render(v)
		}, false)
		refs := map[string]int{}
		irtree.ScanJSIdentsAt(body.String(), func(n string, _ int) { refs[n]++ })
		if refs["eval"] > 0 {
			return nil
		}
		changed := false
		for js, name := range pure {
			if !dead[js] && refs[name] <= own[js] {
				dead[js] = true
				changed = true
			}
		}
		if !changed {
			return dead
		}
	}
}

// writeScopeBody writes the statements of one component's hydration scope.
// ev renders each ExtraVars entry ("" drops it). marks records source marks;
// the props-read analysis renders scopes without them.
func writeScopeBody(b *strings.Builder, result *EmitResult, sig irtree.ComponentSignature, render func(v string) string, marks bool) {
	// stmt writes one body statement, with a source mark when its position
	// is known (dev and source-mapped builds).
	stmt := func(src, js string) {
		p, ok := sig.BodyPos[src]
		marked := marks && result.TrackSources && ok && p.File != "" && p.Line > 0
		if marked {
			b.WriteString(SrcMarkPrefix + itoa(len(result.SrcMarks)) + "*/")
			result.SrcMarks = append(result.SrcMarks, SrcMark{File: p.File, Line: p.Line, Col: p.Col, Lines: true})
		}
		b.WriteString(js)
		b.WriteString(";")
		if marked {
			b.WriteString(SrcMarkEnd)
		}
		b.WriteString("\n")
	}
	// The component's own props object declaration must precede signal
	// initializers: signal RawInits like `createSignal(props.x || "")`
	// evaluate props at hydration time (they can't be const-folded when the
	// props are runtime values hoisted from the parent scope).
	for _, ev := range sig.ExtraVars {
		if strings.HasPrefix(ev, "var props=__krate_props[") {
			if js := render(ev); js != "" {
				b.WriteString(js)
				b.WriteString(";\n")
			}
		}
	}

	// Local values a signal initializer may evaluate at hydration time
	// (e.g. createSignal(initial.value)) must be declared before the signal
	// declarations. These never read signals themselves, so ordering them
	// ahead is safe.
	for _, ev := range sig.PreSignalVars {
		if js := render(ev); js != "" {
			stmt(ev, js)
		}
	}

	for _, s := range sig.Signals {
		val := s.Initial
		if s.RawInit != "" {
			// Non-constant initializer (e.g. createSignal(Math.random())):
			// emit the real expression so the client evaluates it instead of
			// hydrating the signal to undefined.
			val = s.RawInit
		} else if s.IsString {
			val = "'" + escapeJSString(val) + "'"
		} else if !isJSNumberOrKeyword(val) {
			// Any resolved value that is not a recognised JS number/keyword
			// literal is string data whose type wasn't inferred (e.g.
			// "Hello world", "1.2.3", "NaN"). Quote it, or the emitted
			// createSignal(...) is invalid JS / references an undefined
			// global.
			val = "'" + escapeJSString(val) + "'"
		}
		factory := "createSignal(" + val + ")"
		if s.OptionsJS != "" {
			// Preserve the signal's options (e.g. `{ persist: 'key' }`) so
			// the runtime can restore/persist the value across reloads.
			factory = "createSignal(" + val + "," + s.OptionsJS + ")"
		}
		if s.FactoryJS != "" {
			// Reactive primitives whose setter is not a plain write (e.g.
			// createReducer) emit their full factory call instead.
			factory = s.FactoryJS
		}
		b.WriteString("const [")
		b.WriteString(s.Name)
		b.WriteString(",")
		b.WriteString(s.SetterName)
		b.WriteString("]=")
		b.WriteString(factory)
		b.WriteString(";\n")
	}

	// Extra variables (must come before effects/memos that may reference them)
	for _, ev := range sig.ExtraVars {
		if strings.HasPrefix(ev, "var props=__krate_props[") {
			continue
		}
		if js := render(ev); js != "" {
			stmt(ev, js)
		}
	}

	// Function-prop aliases (`var onNavigate = props.onNavigate`): live reads
	// of the registry object declared just above. These must precede the
	// effects/handlers that invoke the aliased function.
	for _, alias := range sig.FuncPropAliases {
		b.WriteString("var ")
		b.WriteString(alias)
		b.WriteString(";\n")
	}

	// External island prop providers. These must run inside this component's
	// IIFE: the props read its signal getters/setters directly.
	for _, js := range sig.IslandBoot {
		b.WriteString(js)
		b.WriteByte('\n')
	}

	// Refs: attach the live DOM node to the ref (object, callback or plain
	// variable) with React semantics. Runs after the extra vars are
	// declared and before any effect, so layout effects see the node.
	for _, rb := range sig.RefBindings {
		writeRefBinding(b, rb)
	}

	// Imperative handles are layout-phase effects registered next to the
	// refs; children's layout effects (and handles) run before parents'.
	for _, eff := range sig.Effects {
		if isRefPhaseEffect(eff) {
			stmt(eff, eff)
		}
	}

	for i, memo := range sig.Memos {
		b.WriteString("const _memo")
		b.WriteString(itoa(i))
		b.WriteString("=")
		b.WriteString(memo)
		b.WriteString(";\n")
	}

	// Effects register here; the runtime runs them in the commit that
	// follows hydration (effects.ts), after every component has bound its
	// refs and DOM, so an effect can read a ref forwarded to a child.
	for _, eff := range sig.Effects {
		if isRefPhaseEffect(eff) {
			continue
		}
		stmt(eff, eff)
	}

	// Slot bindings: compact calls into the shared kbind* helpers.
	for _, sb := range sig.SlotBindings {
		if sb.ExprJS == "" {
			continue
		}
		switch sb.Type {
		case "text":
			b.WriteString("kbindText(")
			b.WriteString(strconv.Quote(string(sb.SlotID)))
			b.WriteString(",()=>")
			b.WriteString(sb.ExprJS)
			b.WriteString(");\n")
		case "list":
			if sb.List != nil {
				// Keyed list runtime: rows adopt the server-rendered DOM by
				// key and are reconciled by key on every change.
				b.WriteString("kbindList(")
				b.WriteString(strconv.Quote(string(sb.SlotID)))
				b.WriteString(",()=>(")
				b.WriteString(sb.List.Source)
				b.WriteString("),")
				if sb.List.Key != "" {
					b.WriteString(sb.List.Key)
				} else {
					b.WriteString("null")
				}
				b.WriteString(",")
				b.WriteString(sb.List.Render)
				if sb.List.Accessor {
					b.WriteString(",1);\n")
				} else {
					b.WriteString(",0);\n")
				}
				continue
			}
			b.WriteString("kbindContent(")
			b.WriteString(strconv.Quote(string(sb.SlotID)))
			b.WriteString(",()=>")
			b.WriteString(sb.ExprJS)
			b.WriteString(");\n")
		case "expr":
			marked := marks && result.TrackSources && sb.Pos.Line > 0 && sb.File != ""
			if marked {
				b.WriteString(SrcMarkPrefix + itoa(len(result.SrcMarks)) + "*/")
				result.SrcMarks = append(result.SrcMarks, SrcMark{File: sb.File, Line: sb.Pos.Line, Col: sb.Pos.Col})
			}
			b.WriteString("kbindContent(")
			b.WriteString(strconv.Quote(string(sb.SlotID)))
			b.WriteString(",()=>")
			b.WriteString(sb.ExprJS)
			b.WriteString(");")
			if marked {
				b.WriteString(SrcMarkEnd)
			}
			b.WriteString("\n")
		case "activity":
			b.WriteString("kbindActivity(")
			b.WriteString(strconv.Quote(string(sb.SlotID)))
			b.WriteString(",()=>(")
			b.WriteString(sb.ExprJS)
			b.WriteString("));\n")
		case "conditional":
			b.WriteString("kbindCond(")
			b.WriteString(strconv.Quote(string(sb.SlotID)))
			b.WriteString(",()=>(")
			b.WriteString(sb.ExprJS)
			b.WriteString("));\n")
		}
	}

	// Event handlers: the runtime maps the React prop (onClick,
	// onChangeCapture, ...) to its native events, phase and delegation.
	for _, h := range sig.Handlers {
		prop := h.Prop
		if prop == "" {
			prop = "on" + h.Event
			if h.Capture {
				prop += "Capture"
			}
		}
		marked := marks && result.TrackSources && h.Pos.Line > 0 && h.File != ""
		if marked {
			b.WriteString(SrcMarkPrefix + itoa(len(result.SrcMarks)) + "*/")
			result.SrcMarks = append(result.SrcMarks, SrcMark{File: h.File, Line: h.Pos.Line, Col: h.Pos.Col})
		}
		b.WriteString("kbindHandler(")
		b.WriteString(strconv.Quote(string(h.ElementSlotID)))
		b.WriteString(",")
		b.WriteString(strconv.Quote(prop))
		b.WriteString(",")
		b.WriteString(h.Body)
		b.WriteString(");")
		if marked {
			b.WriteString(SrcMarkEnd)
		}
		b.WriteString("\n")
	}

	// Attribute bindings: update the attribute on signal changes.
	for _, a := range sig.AttrBindings {
		exprJS := a.ExprSource
		if exprJS == "" && a.SignalName != "" {
			exprJS = a.SignalName + "()"
		}
		if exprJS == "" {
			continue
		}
		if strings.HasPrefix(exprJS, "{") {
			// An object literal (a style object) is an expression body.
			exprJS = "(" + exprJS + ")"
		}
		if a.Guard != "" {
			// The element sits in a hidden conditional branch: leave the
			// expression unevaluated until the branch is shown.
			exprJS = guardedIfRisky(a.Guard, exprJS, attrInactiveValue(a))
		}
		// value/checked/selected are DOM properties, not attributes: setting
		// the attribute after interaction has no effect.
		name := a.AttrName
		if a.AttrName == irtree.TextContentAttr {
			b.WriteString("kbindTextContent(")
			b.WriteString(strconv.Quote(string(a.ElementSlotID)))
			b.WriteString(",()=>")
			b.WriteString(exprJS)
			b.WriteString(");\n")
			continue
		}
		if a.AttrName == irtree.SpreadAttr {
			b.WriteString("kbindSpread(")
			b.WriteString(strconv.Quote(string(a.ElementSlotID)))
			b.WriteString(",()=>")
			b.WriteString(exprJS)
			b.WriteString(");\n")
			continue
		}
		if a.AttrName == irtree.InnerHTMLAttr {
			b.WriteString("kbindInnerHTML(")
			b.WriteString(strconv.Quote(string(a.ElementSlotID)))
			b.WriteString(",()=>")
			b.WriteString(exprJS)
			b.WriteString(");\n")
			continue
		}
		if isFormPropertyAttr(a.AttrName) {
			b.WriteString("kbindProp(")
			if a.Prop != "" {
				name = a.Prop
			}
		} else {
			b.WriteString("kbindAttr(")
		}
		b.WriteString(strconv.Quote(string(a.ElementSlotID)))
		b.WriteString(",")
		b.WriteString(strconv.Quote(name))
		b.WriteString(",()=>")
		b.WriteString(exprJS)
		b.WriteString(");\n")
	}

}

// pageNeedsOwners reports whether any client component registers effects,
// in which case every component scope declares its owner.
func pageNeedsOwners(result *EmitResult) bool {
	for _, sig := range result.Signatures {
		// Components in conditional branches need owners to unmount and
		// remount with fresh state when the branch toggles.
		if sig.Tier == irtree.TierClient && (len(sig.Effects) > 0 || len(sig.Conds) > 0) {
			return true
		}
	}
	return false
}

// anyScopeRemounts reports whether an emitted scope sits in a conditional
// branch that remounts it, so the script calls krateMount.
func anyScopeRemounts(sigs []irtree.ComponentSignature, skip map[int]bool) bool {
	for i, sig := range sigs {
		if sig.Tier == irtree.TierClient && !skip[i] && hasRemountCond(sig.Conds) {
			return true
		}
	}
	return false
}

// writeOwnerDecl emits the krateOwner call that opens a component scope:
// its id, enclosing component, conditional branches and list slot.
// fn is __ko (krateOwner) or __km (krateMount, which always takes the conds
// and slot arguments). The call is left open for the caller to close.
func writeOwnerDecl(b *strings.Builder, sig irtree.ComponentSignature, fn string) {
	b.WriteString(fn)
	b.WriteString("(")
	b.WriteString(strconv.Quote(string(sig.ComponentID)))
	b.WriteString(",")
	if sig.ParentID != "" {
		b.WriteString(strconv.Quote(string(sig.ParentID)))
	} else {
		b.WriteString("null")
	}
	if fn == "__km" || len(sig.Conds) > 0 || sig.ListSlot != "" {
		b.WriteString(",[")
		for i, c := range sig.Conds {
			if i > 0 {
				b.WriteString(",")
			}
			b.WriteString("[")
			b.WriteString(strconv.Quote(string(c.SlotID)))
			b.WriteString(",")
			b.WriteString(strconv.Quote(c.Branch))
			if c.InitiallyShown {
				b.WriteString(",1]")
			} else {
				b.WriteString(",0]")
			}
		}
		b.WriteString("]")
		if sig.ListSlot != "" {
			b.WriteString(",")
			b.WriteString(strconv.Quote(string(sig.ListSlot)))
		} else if fn == "__km" {
			b.WriteString(",null")
		}
	}
}

// writeRefBinding emits kbindRef(id, get, assign). get returns the ref value
// (re-read reactively, so a changed callback identity re-binds); assign is the
// fallback setter for a plain variable that is neither a callback nor a
// {current} object.
func writeRefBinding(b *strings.Builder, rb irtree.RefBinding) {
	b.WriteString("kbindRef(")
	b.WriteString(strconv.Quote(string(rb.ElementSlotID)))
	switch {
	case rb.Callback != "":
		b.WriteString(",()=>(")
		b.WriteString(rb.Callback)
		b.WriteString(")")
	case rb.Adaptive:
		b.WriteString(",()=>")
		b.WriteString(rb.Target)
		b.WriteString(",v=>{")
		b.WriteString(rb.Target)
		b.WriteString("=v;}")
	default:
		b.WriteString(",null,v=>{")
		b.WriteString(rb.Target)
		b.WriteString("=v;}")
	}
	b.WriteString(");\n")
}

// isRefPhaseEffect reports effects that belong to the ref phase rather than
// the effect queue (useImperativeHandle).
func isRefPhaseEffect(eff string) bool {
	return strings.HasPrefix(eff, "useImperativeHandle(")
}

// isFormPropertyAttr reports whether an attribute is really a DOM property on
// form controls (value/checked/selected) that must be set via the property, not
// the attribute, to reflect programmatic updates after user interaction.
func isFormPropertyAttr(name string) bool {
	return htmlspec.IsPropertyAttr(name)
}

// isJSNumberOrKeyword reports whether v is a valid JS numeric literal or a
// boolean/null keyword, and therefore safe to emit unquoted.
func isJSNumberOrKeyword(v string) bool {
	switch v {
	case "true", "false", "null", "undefined", "NaN", "Infinity", "-Infinity":
		return true
	}
	if v == "" {
		return false
	}
	if _, err := strconv.ParseFloat(v, 64); err == nil {
		return true
	}
	return false
}

// CompatBootstrapJS exposes the small set of React compatibility APIs that
// transpiled source components can reference directly in their hydration
// IIFEs (there is no module import inside the emitted IIFE). Compiled packages
// use the Preact compat chunks instead.
const CompatBootstrapJS = `
window.useImperativeHandle=function(ref,create,deps){createEffectDeps(function(){return ref?krateSetRef(ref,create()):void 0;},typeof deps==='function'?deps:deps?function(){return deps;}:null,'layout');};
window.useDebugValue=function(){};
window.createRef=function(){return {current:null};};
window.isValidElement=function(v){return (typeof Node!=='undefined'&&v instanceof Node)||(v&&typeof v==='object');};
window.Children={toArray:function(c){if(c==null||c===false||c===true)return [];if(Array.isArray(c)){var o=[];for(var i=0;i<c.length;i++){var a=window.Children.toArray(c[i]);for(var j=0;j<a.length;j++)o.push(a[j]);}return o;}return [c];},count:function(c){return window.Children.toArray(c).length;},only:function(c){return window.Children.toArray(c)[0];},map:function(c,fn){return window.Children.toArray(c).map(fn);},forEach:function(c,fn){var a=window.Children.toArray(c);for(var i=0;i<a.length;i++)fn(a[i],i);}};
window.cloneElement=function(el,props){if(el==null||el===false||el===true)return el;var n=(typeof Node!=='undefined'&&el instanceof Node)?el.cloneNode(true):el;if(props&&n&&n.nodeType===1){for(var k in props){if(k==='children')continue;var v=props[k];if(v==null||v===false)continue;if(k==='className'||k==='class'){n.setAttribute('class',String(v));}else if(k==='style'&&typeof v==='object'){for(var s in v)n.style[s]=v[s];}else if(k.indexOf('on')===0&&typeof v==='function'){krateOn(n,k,v);}else{n.setAttribute(k,String(v));}}}if(arguments.length>2){while(n.firstChild)n.removeChild(n.firstChild);for(var i=2;i<arguments.length;i++){var c=arguments[i];if(c==null||c===false||c===true)continue;n.appendChild(typeof Node!=='undefined'&&c instanceof Node?c:document.createTextNode(String(c)));}}return n;};
`

// devRegisterJS defines the dev-only helper each client scope calls at the
// end of its hydration: it records the scope's hydration time in
// __krate_dev_hydration[key] (ms), when it started in
// __krate_dev_hydration_start[key] (ms after navigation start) and its
// signal getters in __krate_dev_signals ({c: key, name, get}), replacing the
// entries of an earlier mount. It is global because lazy chunks call it too.
const devRegisterJS = "globalThis.__krate_dev_reg=globalThis.__krate_dev_reg||function(c,t,s){var g=globalThis,h=g.__krate_dev_hydration||(g.__krate_dev_hydration={}),a=g.__krate_dev_hydration_start||(g.__krate_dev_hydration_start={});h[c]=Math.round((performance.now()-t)*1000)/1000;a[c]=Math.round(t*1000)/1000;var l=g.__krate_dev_signals||(g.__krate_dev_signals=[]);for(var i=0;i<s.length;i++){var e={c:c,name:s[i][0],get:s[i][1]},k=-1;for(var j=0;j<l.length;j++){if(l[j].c===c&&l[j].name===e.name){k=j;break;}}if(k<0)l.push(e);else l[k]=e;}};\n"

// devRegisterCall registers one scope's signals and hydration time.
func devRegisterCall(sig irtree.ComponentSignature) string {
	var b strings.Builder
	b.WriteString("__krate_dev_reg(")
	b.WriteString(strconv.Quote(string(sig.ComponentID)))
	b.WriteString(",__kdt,[")
	for i, s := range sig.Signals {
		if i > 0 {
			b.WriteByte(',')
		}
		b.WriteString("[")
		b.WriteString(strconv.Quote(s.Name))
		b.WriteString(",")
		b.WriteString(s.Name)
		b.WriteString("]")
	}
	b.WriteString("]);\n")
	return b.String()
}
