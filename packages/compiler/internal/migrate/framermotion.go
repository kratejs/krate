package migrate

import (
	"encoding/json"
	"os"
	"path/filepath"
	"sort"
	"strings"
)

// framer-motion and motion.
//
// @krate/motion has motion/react's API: in a Krate page the compiler turns
// <motion.div> into a plain element animated by the engine, and in a "use
// client" component (a Preact island) the build resolves it to an island build
// rendered by Preact. A module that imports framer-motion or motion/react
// otherwise runs as an island with motion's React code. When every name the
// project's modules import from framer-motion, motion/react,
// framer-motion/dom and motion (the vanilla entry) is provided, the imports
// are pointed at @krate/motion. One unsupported name anywhere keeps all of
// them: motion components of different modules nest (variants, presence) and
// must share one library.

const krateMotionModule = "@krate/motion"

// motionModules are the specifiers moved to @krate/motion.
var motionModules = []string{"framer-motion", "motion/react", "framer-motion/dom", "motion", "motion/react-m", "framer-motion/m"}

// krateMotionNames are the framer-motion exports @krate/motion provides,
// values and types. TestKrateMotionNamesExist keeps the list in step with
// packages/motion.
var krateMotionNames = setOf(
	// components
	"motion", "m", "AnimatePresence", "MotionConfig", "LayoutGroup", "LazyMotion", "Reorder", "domAnimation", "domMax", "domMin",
	// hooks
	"useMotionValue", "useTransform", "useSpring", "useVelocity", "useScroll", "useInView", "useAnimate", "useAnimation",
	"useAnimationControls", "useMotionValueEvent", "useMotionTemplate", "useReducedMotion", "useTime", "useAnimationFrame",
	"useCycle", "useDragControls", "usePresence", "useIsPresent", "useWillChange",
	// functions and values
	"animate", "stagger", "scroll", "scrollInfo", "inView", "hover", "press", "motionValue", "MotionValue", "isMotionValue",
	"transform", "interpolate", "mix", "wrap", "clamp", "progress", "frame", "cancelFrame", "frameData", "frameSteps",
	"spring", "inertia", "keyframes", "animationControls", "easeIn", "easeOut", "easeInOut", "circIn", "circOut",
	"circInOut", "backIn", "backOut", "backInOut", "anticipate", "cubicBezier", "steps", "linear", "mirrorEasing",
	"reverseEasing", "animateValue", "MotionGlobalConfig", "DragControls", "transformValue", "delay", "distance",
	"distance2D", "pipe", "noop", "isValidMotionProp", "isDragActive",
	// types
	"Variants", "Variant", "Transition", "TargetAndTransition", "MotionProps", "MotionStyle", "HTMLMotionProps",
	"SVGMotionProps", "PanInfo", "AnimationPlaybackControls", "AnimationScope", "Easing", "EasingDefinition",
	"MotionComponent", "VariantLabels", "LegacyAnimationControls", "Point", "EventInfo", "SpringOptions",
	"ScrollOffset", "ScrollInfo",
)

// framerMotionUnsupported explains the framer-motion exports @krate/motion
// does not have.
var framerMotionUnsupported = map[string]string{
	"useAnimatedState":           "it is not a public Motion API",
	"useInstantLayoutTransition": "@krate/motion has no instant layout transitions",
	"useResetProjection":         "@krate/motion has no projection reset",
	"MotionConfigContext":        "@krate/motion has no React contexts in Krate pages",
	"PresenceContext":            "@krate/motion has no React contexts in Krate pages",
	"LayoutGroupContext":         "@krate/motion has no React contexts in Krate pages",
	"MotionContext":              "@krate/motion has no React contexts in Krate pages",
	"useDomEvent":                "use addEventListener in an effect",
	"useAnimateMini":             "use useAnimate",
	"animateMini":                "use animate",
	"AnimateSharedLayout":        "use LayoutGroup",
}

func isMotionSpecifier(spec string) bool {
	for _, m := range motionModules {
		if spec == m {
			return true
		}
	}
	return false
}

type motionModuleScan struct {
	file     *PlannedFile
	names    []string
	blockers []string
}

func scanMotionModule(f *PlannedFile, src string) *motionModuleScan {
	scan := &motionModuleScan{file: f}
	uses := false
	for _, m := range threeImportStmt.FindAllStringSubmatch(src, -1) {
		kind, clause, spec := m[1], m[2], m[3]
		if kind == "export" && !strings.Contains(clause, "{") && !strings.Contains(clause, "*") {
			continue
		}
		switch {
		case isMotionSpecifier(spec):
			uses = true
			names, all := threeClauseNames(src, clause)
			if all {
				continue
			}
			scan.names = append(scan.names, names...)
		case strings.HasPrefix(spec, "framer-motion/") || strings.HasPrefix(spec, "motion/"):
			uses = true
			scan.blockers = append(scan.blockers, "imports "+spec+"; @krate/motion provides framer-motion, motion/react and the vanilla motion entry")
		}
	}
	for _, m := range konvaBareImport.FindAllStringSubmatch(src, -1) {
		if isMotionSpecifier(m[1]) {
			uses = true
		}
	}
	for _, n := range scan.names {
		if krateMotionNames[n] {
			continue
		}
		reason := "@krate/motion does not export it"
		if why, ok := framerMotionUnsupported[n]; ok {
			reason = why
		}
		scan.blockers = append(scan.blockers, "uses "+n+" from framer-motion: "+reason)
	}
	if !uses {
		return nil
	}
	return scan
}

func mentionsMotion(src string) bool {
	return strings.Contains(src, "framer-motion") || strings.Contains(src, `"motion`) || strings.Contains(src, `'motion`)
}

// migrateFramerMotion points framer-motion and motion imports at
// @krate/motion when every module only uses what @krate/motion provides,
// and reports what kept them otherwise.
func migrateFramerMotion(rep *Report, root string) {
	var scans []*motionModuleScan
	for i := range rep.Files {
		f := &rep.Files[i]
		if len(f.Content) == 0 || f.Kind == KindPublic || f.Kind == KindPackage || !isModuleSource(fileLabel(f)) {
			continue
		}
		src := string(f.Content)
		if !mentionsMotion(src) {
			continue
		}
		if scan := scanMotionModule(f, src); scan != nil {
			scans = append(scans, scan)
		}
	}
	if len(scans) == 0 {
		return
	}
	var blocked []*motionModuleScan
	for _, s := range scans {
		if len(s.blockers) > 0 {
			blocked = append(blocked, s)
		}
	}
	if len(blocked) > 0 {
		for _, s := range blocked {
			for _, b := range s.blockers {
				rep.Manual = append(rep.Manual, ManualItem{
					Source:   fileLabel(s.file),
					Reason:   "framer-motion stays (its components run as islands with motion's React code): this module " + b,
					Hint:     "replace that API, then re-run the migration to move the animated modules to @krate/motion; see https://krate.js.org/docs/features/motion/",
					Severity: SeverityAdvisory,
				})
			}
		}
		rep.Warnings = append(rep.Warnings, "kept framer-motion in "+plural(len(scans), "module")+": "+plural(len(blocked), "module")+" use APIs @krate/motion does not provide (listed under manual items)")
		return
	}
	var all []string
	for _, s := range scans {
		src := string(s.file.Content)
		for _, m := range motionModules {
			src = replaceModule(src, m, krateMotionModule)
		}
		s.file.Content = []byte(src)
		names := uniqueSorted(s.names)
		all = append(all, names...)
		note := "rewrote framer-motion imports to @krate/motion"
		if len(names) > 0 {
			note += " (" + strings.Join(names, ", ") + ")"
		}
		s.file.Rewrites = append(s.file.Rewrites, note+": motion elements compile to plain elements in Krate pages (a Preact island in a \"use client\" component) instead of running motion's React code")
	}
	all = uniqueSorted(all)
	sort.Strings(all)
	msg := "moved " + plural(len(scans), "module") + " from framer-motion to @krate/motion"
	if len(all) > 0 {
		msg += " (" + strings.Join(all, ", ") + ")"
	}
	rep.Warnings = append(rep.Warnings, msg+"; remove framer-motion and motion from the dependencies once nothing else imports them")
	addKrateMotionDependency(rep, root)
}

// addKrateMotionDependency adds @krate/motion to the planned package.json,
// or asks for it when the migration does not update package.json.
func addKrateMotionDependency(rep *Report, root string) {
	for i := range rep.Files {
		f := &rep.Files[i]
		if f.Kind != KindPackage || len(f.Content) == 0 {
			continue
		}
		var pkg map[string]any
		if json.Unmarshal(f.Content, &pkg) != nil {
			break
		}
		deps, _ := pkg["dependencies"].(map[string]any)
		if deps == nil {
			deps = map[string]any{}
		}
		if _, ok := deps[krateMotionModule]; ok {
			return
		}
		spec := rep.specs.spec(krateMotionModule)
		deps[krateMotionModule] = spec
		pkg["dependencies"] = deps
		data, err := marshalPackageJSON(f.Content, pkg)
		if err != nil {
			break
		}
		f.Content = data
		f.Rewrites = append(f.Rewrites, "dependencies added: "+krateMotionModule+"@"+spec+" (replaces framer-motion)")
		return
	}
	if data, err := os.ReadFile(filepath.Join(root, "package.json")); err == nil && strings.Contains(string(data), `"`+krateMotionModule+`"`) {
		return
	}
	rep.Manual = append(rep.Manual, ManualItem{
		Source: "package.json",
		Reason: "the animated modules now import @krate/motion, which is not a dependency yet",
		Hint:   "pnpm add @krate/motion (or re-run without --no-update-package)",
	})
}
