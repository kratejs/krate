package migrate

import "regexp"

var catchAllSegment = regexp.MustCompile(`\[\[?\.\.\.([A-Za-z_$][\w$]*)\]\]?`)

// rewriteCatchAllParams adapts reads of a catch-all param in a page or layout.
// Krate passes it as the matched segments joined with "/", where Next passes
// string[]: `params.slug.join("/")` becomes `params.slug`, and any other array
// use of the param is reported.
func rewriteCatchAllParams(src, target string) (string, []string, []string) {
	var rewrites, manual []string
	for _, m := range catchAllSegment.FindAllStringSubmatch(target, -1) {
		name := regexp.QuoteMeta(m[1])
		join := regexp.MustCompile(`\b` + name + `\s*\.join\(\s*(?:"/"|'/'|` + "`/`" + `)\s*\)`)
		if join.MatchString(src) {
			src = join.ReplaceAllString(src, m[1])
			rewrites = append(rewrites, "catch-all param "+m[1]+" is already a \"/\"-joined string in Krate: dropped its .join(\"/\")")
		}
		arrayUse := regexp.MustCompile(`(?:\bparams\??\.|\)\??\.|[^.\w$]|^)` + name + `\s*(?:\?\.)?(?:\.\s*(?:map|join|slice|at|length|includes|filter|forEach|indexOf|every|some|reduce|find|flatMap)\b|\[)`)
		if arrayUse.MatchString(src) {
			manual = append(manual, "catch-all param "+m[1]+" is used as an array, but Krate passes the matched segments joined with \"/\" (\"a/b\"), not string[]; read it as "+m[1]+".split(\"/\") (an empty optional catch-all is \"\")")
		}
	}
	return src, rewrites, manual
}
