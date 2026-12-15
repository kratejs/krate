package config

import (
	"encoding/json"
	"fmt"
	"strconv"
	"strings"

	"github.com/kratejs/krate/packages/compiler/internal/lexer"
)

type configParser struct {
	tokens []lexer.Token
	pos    int
}

func (p *configParser) peek() lexer.Token {
	if p.pos >= len(p.tokens) {
		return lexer.Token{Kind: lexer.EOF}
	}
	return p.tokens[p.pos]
}

func (p *configParser) advance() lexer.Token {
	t := p.peek()
	p.pos++
	return t
}

func (p *configParser) skip(kind lexer.Kind) bool {
	if p.peek().Kind == kind {
		p.advance()
		return true
	}
	return false
}

func parseTSConfig(src string, cfg *Config) error {
	raw := lexer.New(src).Tokenize()
	var toks []lexer.Token
	for _, t := range raw {
		if t.Kind != lexer.Whitespace {
			toks = append(toks, t)
		}
	}
	p := &configParser{tokens: toks}
	return p.parseRoot(cfg)
}

func (p *configParser) parseRoot(cfg *Config) error {
	if err := p.expect(lexer.Export, "export"); err != nil {
		return err
	}
	if err := p.expect(lexer.Default_, "default"); err != nil {
		return err
	}
	obj, err := p.parseObject()
	if err != nil {
		return err
	}
	if err := checkStaticTypes(obj); err != nil {
		return err
	}
	recordUnknownKeys(obj)
	for _, prop := range obj {
		if err := applyConfigProp(cfg, prop.key, prop.val); err != nil {
			return fmt.Errorf("property %q: %w", prop.key, err)
		}
	}
	return nil
}

// staticTypeError marks a statically parsed value whose type does not match the
// config schema. Load reports it like the JS-evaluated path does.
type staticTypeError struct{ err error }

func (e *staticTypeError) Error() string { return e.err.Error() }
func (e *staticTypeError) Unwrap() error { return e.err }

// checkStaticTypes decodes the parsed object through the same JSON schema the
// evaluated path uses, so a mistyped nested value (a string where a number or
// boolean is expected) is an error instead of being skipped by the per-key
// appliers below.
func checkStaticTypes(obj []configProp) error {
	m := make(map[string]interface{}, len(obj))
	for _, prop := range obj {
		m[prop.key] = prop.val
	}
	data, err := json.Marshal(m)
	if err != nil {
		return nil
	}
	if err := json.Unmarshal(data, &Config{}); err != nil {
		return &staticTypeError{err: err}
	}
	return nil
}

// recordUnknownKeys appends a warning for each unrecognized top-level or nested
// key. Called after a successful static parse so typos surface, mirroring the
// JS-executed path (UnknownKeyWarnings).
func recordUnknownKeys(obj []configProp) {
	m := make(map[string]interface{}, len(obj))
	for _, prop := range obj {
		m[prop.key] = prop.val
	}
	data, err := json.Marshal(m)
	if err != nil {
		return
	}
	Warnings = append(Warnings, UnknownKeyWarnings(data)...)
}

type configProp struct {
	key string
	val interface{}
}

func (p *configParser) parseObject() ([]configProp, error) {
	if err := p.expect(lexer.LBRACE, "{"); err != nil {
		return nil, err
	}
	var props []configProp
	for p.peek().Kind != lexer.RBRACE && p.peek().Kind != lexer.EOF {
		if len(props) > 0 {
			p.skip(lexer.COMMA)
		}
		if p.peek().Kind == lexer.RBRACE || p.peek().Kind == lexer.EOF {
			break
		}
		key, err := p.parseKey()
		if err != nil {
			return nil, err
		}
		if err := p.expect(lexer.COLON, ":"); err != nil {
			return nil, err
		}
		val, err := p.parseValue()
		if err != nil {
			return nil, fmt.Errorf("key %q: %w", key, err)
		}
		props = append(props, configProp{key, val})
	}
	if err := p.expect(lexer.RBRACE, "}"); err != nil {
		return nil, err
	}
	return props, nil
}

func (p *configParser) parseKey() (string, error) {
	t := p.advance()
	if t.Kind == lexer.String {
		v := t.Value
		if len(v) >= 2 {
			v = v[1 : len(v)-1]
		}
		return v, nil
	}
	// Accept identifiers AND reserved words used as property names (e.g.
	// `type`, `default`, `class`). Any token whose value is a valid identifier
	// is a valid unquoted object key in JS/TS.
	if isIdentifierName(t.Value) {
		return t.Value, nil
	}
	return "", fmt.Errorf("expected property key (identifier or string), got %q at line %d", t.Value, t.Line)
}

// isIdentifierName reports whether s is a valid JS identifier (ASCII subset),
// used to accept reserved words as object keys.
func isIdentifierName(s string) bool {
	if s == "" {
		return false
	}
	for i, r := range s {
		switch {
		case r == '_' || r == '$':
		case r >= 'a' && r <= 'z', r >= 'A' && r <= 'Z':
		case i > 0 && r >= '0' && r <= '9':
		default:
			return false
		}
	}
	return true
}

func (p *configParser) parseValue() (interface{}, error) {
	t := p.peek()
	switch t.Kind {
	case lexer.String:
		p.advance()
		s := t.Value
		if len(s) >= 2 {
			s = s[1 : len(s)-1]
		}
		return s, nil
	case lexer.Number:
		p.advance()
		return parseNumber(t.Value)
	case lexer.True:
		p.advance()
		return true, nil
	case lexer.False:
		p.advance()
		return false, nil
	case lexer.Null_:
		p.advance()
		return nil, nil
	case lexer.LBRACE:
		props, err := p.parseObject()
		if err != nil {
			return nil, err
		}
		m := make(map[string]interface{}, len(props))
		for _, prop := range props {
			m[prop.key] = prop.val
		}
		return m, nil
	case lexer.LBRACKET:
		return p.parseArray()
	default:
		return nil, fmt.Errorf("unexpected token %q at line %d", t.Value, t.Line)
	}
}

func (p *configParser) parseArray() ([]interface{}, error) {
	p.advance()
	var items []interface{}
	for p.peek().Kind != lexer.RBRACKET && p.peek().Kind != lexer.EOF {
		if len(items) > 0 {
			p.skip(lexer.COMMA)
		}
		if p.peek().Kind == lexer.RBRACKET || p.peek().Kind == lexer.EOF {
			break
		}
		val, err := p.parseValue()
		if err != nil {
			return nil, err
		}
		items = append(items, val)
	}
	if err := p.expect(lexer.RBRACKET, "]"); err != nil {
		return nil, err
	}
	return items, nil
}

func (p *configParser) expect(kind lexer.Kind, desc string) error {
	t := p.advance()
	if t.Kind != kind {
		return fmt.Errorf("expected %s, got %q at line %d", desc, t.Value, t.Line)
	}
	return nil
}

func parseNumber(s string) (interface{}, error) {
	if i, err := strconv.ParseInt(s, 10, 64); err == nil {
		return i, nil
	}
	if f, err := strconv.ParseFloat(s, 64); err == nil {
		return f, nil
	}
	return nil, fmt.Errorf("invalid number %q", s)
}

// configInt coerces a parsed numeric config value to int.
func configInt(v interface{}) (int, bool) {
	switch n := v.(type) {
	case int64:
		return int(n), true
	case float64:
		return int(n), true
	case int:
		return n, true
	}
	return 0, false
}

// configInt64 coerces a parsed numeric config value to int64.
func configInt64(v interface{}) (int64, bool) {
	switch n := v.(type) {
	case int64:
		return n, true
	case float64:
		return int64(n), true
	case int:
		return int64(n), true
	}
	return 0, false
}

// configStrings appends the string items of a parsed array to dst.
func configStrings(dst []string, v interface{}) []string {
	arr, ok := v.([]interface{})
	if !ok {
		return dst
	}
	for _, item := range arr {
		if s, ok := item.(string); ok {
			dst = append(dst, s)
		}
	}
	return dst
}

// parseSidecar builds a SidecarConfig from a statically parsed object.
func parseSidecar(v interface{}) (*SidecarConfig, error) {
	m, ok := v.(map[string]interface{})
	if !ok {
		return nil, fmt.Errorf("expected object, got %T", v)
	}
	sc := &SidecarConfig{}
	for k, raw := range m {
		switch k {
		case "command":
			if s, ok := raw.(string); ok {
				sc.Command = s
			}
		case "args":
			sc.Args = configStrings(sc.Args, raw)
		case "cwd":
			if s, ok := raw.(string); ok {
				sc.Cwd = s
			}
		case "env":
			if em, ok := raw.(map[string]interface{}); ok {
				sc.Env = make(map[string]string, len(em))
				for ek, ev := range em {
					if es, ok := ev.(string); ok {
						sc.Env[ek] = es
					}
				}
			}
		case "port":
			if n, ok := configInt(raw); ok {
				sc.Port = n
			}
		case "target":
			if s, ok := raw.(string); ok {
				sc.Target = s
			}
		case "prefix":
			if s, ok := raw.(string); ok {
				sc.Prefix = s
			}
		}
	}
	return sc, nil
}

// interfaceStrings converts a parsed JSON array of values to []string.
func interfaceStrings(arr []interface{}) []string {
	out := make([]string, 0, len(arr))
	for _, v := range arr {
		if s, ok := v.(string); ok {
			out = append(out, s)
		}
	}
	return out
}

func interfaceStringMap(m map[string]interface{}) map[string]string {
	out := make(map[string]string, len(m))
	for k, v := range m {
		if s, ok := v.(string); ok {
			out[k] = s
		}
	}
	return out
}

func applyConfigProp(cfg *Config, key string, val interface{}) error {
	switch key {
	case "entry":
		s, ok := val.(string)
		if !ok {
			return fmt.Errorf("expected string, got %T", val)
		}
		cfg.Entry = s
	case "outDir":
		s, ok := val.(string)
		if !ok {
			return fmt.Errorf("expected string, got %T", val)
		}
		cfg.OutDir = s
	case "pagesDir":
		s, ok := val.(string)
		if !ok {
			return fmt.Errorf("expected string, got %T", val)
		}
		cfg.PagesDir = s
	case "publicDir":
		s, ok := val.(string)
		if !ok {
			return fmt.Errorf("expected string, got %T", val)
		}
		cfg.PublicDir = s
	case "minify":
		b, ok := val.(bool)
		if !ok {
			return fmt.Errorf("expected boolean, got %T", val)
		}
		cfg.Minify = b
	case "minifyHTML":
		b, ok := val.(bool)
		if !ok {
			return fmt.Errorf("expected boolean, got %T", val)
		}
		cfg.MinifyHTML = b
	case "minifyCSS":
		b, ok := val.(bool)
		if !ok {
			return fmt.Errorf("expected boolean, got %T", val)
		}
		cfg.MinifyCSS = b
	case "minifyJS":
		b, ok := val.(bool)
		if !ok {
			return fmt.Errorf("expected boolean, got %T", val)
		}
		cfg.MinifyJS = b
	case "sourcemap":
		b, ok := val.(bool)
		if !ok {
			return fmt.Errorf("expected boolean, got %T", val)
		}
		cfg.Sourcemap = b
	case "sharedChunks":
		b, ok := val.(bool)
		if !ok {
			return fmt.Errorf("expected boolean, got %T", val)
		}
		cfg.SharedChunks = &b
	case "basePath":
		s, ok := val.(string)
		if !ok {
			return fmt.Errorf("expected string, got %T", val)
		}
		cfg.BasePath = s
	case "compat":
		m, ok := val.(map[string]interface{})
		if !ok {
			return fmt.Errorf("expected object, got %T", val)
		}
		for k, v := range m {
			switch k {
			case "mode":
				if s, ok := v.(string); ok {
					cfg.Compat.Mode = s
				}
			case "userAgent":
				if b, ok := v.(bool); ok {
					cfg.Compat.UserAgent = b
				}
			}
		}
	case "compress":
		m, ok := val.(map[string]interface{})
		if !ok {
			return fmt.Errorf("expected object, got %T", val)
		}
		for k, v := range m {
			switch k {
			case "brotli":
				if b, ok := v.(bool); ok {
					cfg.Compress.Brotli = &b
				}
			case "gzip":
				if b, ok := v.(bool); ok {
					cfg.Compress.Gzip = &b
				}
			}
		}
	case "head":
		data, err := json.Marshal(val)
		if err != nil {
			return err
		}
		var hc HeadConfig
		if err := json.Unmarshal(data, &hc); err != nil {
			return err
		}
		cfg.Head = hc
	case "auth":
		data, err := json.Marshal(val)
		if err != nil {
			return err
		}
		var ac AuthConfig
		if err := json.Unmarshal(data, &ac); err != nil {
			return fmt.Errorf("auth: %w", err)
		}
		cfg.Auth = ac
	case "security":
		data, err := json.Marshal(val)
		if err != nil {
			return err
		}
		var sc SecurityConfig
		if err := json.Unmarshal(data, &sc); err != nil {
			return err
		}
		cfg.Security = sc
	case "headers":
		data, err := json.Marshal(val)
		if err != nil {
			return err
		}
		var hr []HeaderRule
		if err := json.Unmarshal(data, &hr); err != nil {
			return err
		}
		cfg.Headers = hr
	case "images":
		data, err := json.Marshal(val)
		if err != nil {
			return err
		}
		var ic ImagesConfig
		if err := json.Unmarshal(data, &ic); err != nil {
			return err
		}
		cfg.Images = ic
	case "react":
		data, err := json.Marshal(val)
		if err != nil {
			return err
		}
		var rc ReactConfig
		if err := json.Unmarshal(data, &rc); err != nil {
			return err
		}
		cfg.React = rc
	case "deploy":
		data, err := json.Marshal(val)
		if err != nil {
			return err
		}
		var dc DeployConfig
		if err := json.Unmarshal(data, &dc); err != nil {
			return err
		}
		cfg.Deploy = dc
	case "spa":
		if b, ok := val.(bool); ok {
			cfg.SPA = &b
		} else {
			return fmt.Errorf("spa: expected boolean, got %T", val)
		}
	case "viewTransitions":
		switch v := val.(type) {
		case bool:
			if v {
				cfg.ViewTransitions = "auto"
			} else {
				cfg.ViewTransitions = "off"
			}
		case string:
			switch strings.ToLower(strings.TrimSpace(v)) {
			case "", "auto", "on", "true":
				cfg.ViewTransitions = "auto"
			case "off", "false", "none":
				cfg.ViewTransitions = "off"
			default:
				return fmt.Errorf("viewTransitions: expected \"auto\" or \"off\", got %q", v)
			}
		default:
			return fmt.Errorf("viewTransitions: expected boolean or string, got %T", val)
		}
	case "ppr":
		switch v := val.(type) {
		case bool:
			cfg.PPR = v
		case map[string]interface{}:
			cfg.PPR = true
			if n, ok := v["revalidate"]; ok {
				switch rv := n.(type) {
				case int64:
					cfg.PPRRevalidate = int(rv)
				case float64:
					cfg.PPRRevalidate = int(rv)
				default:
					return fmt.Errorf("ppr.revalidate: expected number, got %T", n)
				}
			}
		default:
			return fmt.Errorf("ppr: expected boolean or object, got %T", val)
		}
	case "server":
		m, ok := val.(map[string]interface{})
		if !ok {
			return fmt.Errorf("expected object, got %T", val)
		}
		for k, v := range m {
			switch k {
			case "host":
				if s, ok := v.(string); ok {
					cfg.Server.Host = s
				}
			case "port":
				if n, ok := configInt(v); ok {
					cfg.Server.Port = n
				}
			case "maxBodySize":
				if n, ok := configInt64(v); ok {
					cfg.Server.MaxBodySize = n
				}
			case "trustProxy":
				if b, ok := v.(bool); ok {
					cfg.Server.TrustProxy = b
					cfg.Server.TrustProxySet = true
				}
			case "trustedProxies":
				if n, ok := configInt(v); ok {
					cfg.Server.TrustedProxies = n
				}
			case "shutdownTimeout":
				if n, ok := configInt(v); ok {
					cfg.Server.ShutdownTimeout = n
				}
			}
		}
	case "cors":
		m, ok := val.(map[string]interface{})
		if !ok {
			return fmt.Errorf("expected object, got %T", val)
		}
		for k, v := range m {
			switch k {
			case "enabled":
				if b, ok := v.(bool); ok {
					cfg.CORS.Enabled = b
				}
			case "origins":
				cfg.CORS.Origins = configStrings(cfg.CORS.Origins, v)
			case "methods":
				cfg.CORS.Methods = configStrings(cfg.CORS.Methods, v)
			case "headers":
				cfg.CORS.Headers = configStrings(cfg.CORS.Headers, v)
			case "credentials":
				if b, ok := v.(bool); ok {
					cfg.CORS.Credentials = b
				}
			case "maxAge":
				if n, ok := configInt(v); ok {
					cfg.CORS.MaxAge = n
				}
			}
		}
	case "api":
		m, ok := val.(map[string]interface{})
		if !ok {
			return fmt.Errorf("expected object, got %T", val)
		}
		if sc, ok := m["sidecar"]; ok && sc != nil {
			parsed, err := parseSidecar(sc)
			if err != nil {
				return fmt.Errorf("api.sidecar: %w", err)
			}
			cfg.API.Sidecar = parsed
		}
	case "seo":
		m, ok := val.(map[string]interface{})
		if !ok {
			return fmt.Errorf("expected object, got %T", val)
		}
		for k, v := range m {
			s, _ := v.(string)
			switch k {
			case "baseUrl":
				cfg.SEO.BaseURL = s
			case "siteName":
				cfg.SEO.SiteName = s
			case "description":
				cfg.SEO.Description = s
			case "image":
				cfg.SEO.Image = s
			case "titleTemplate":
				cfg.SEO.TitleTemplate = s
			case "twitter":
				cfg.SEO.Twitter = s
			case "themeColor":
				cfg.SEO.ThemeColor = s
			case "locale":
				cfg.SEO.Locale = s
			case "icon":
				cfg.SEO.Icon = s
			}
		}
	case "site":
		m, ok := val.(map[string]interface{})
		if !ok {
			return fmt.Errorf("expected object, got %T", val)
		}
		for k, v := range m {
			s, _ := v.(string)
			switch k {
			case "htmlAttributes", "bodyAttributes":
				obj, ok := v.(map[string]interface{})
				if !ok {
					return fmt.Errorf("site.%s: expected an object of attributes, got %T", k, v)
				}
				attrs, err := AttrMapFrom(obj)
				if err != nil {
					return fmt.Errorf("site.%s: %w", k, err)
				}
				if k == "htmlAttributes" {
					cfg.Site.HTMLAttributes = attrs
				} else {
					cfg.Site.BodyAttributes = attrs
				}
			case "url":
				cfg.Site.URL = s
			case "name":
				cfg.Site.Name = s
			case "description":
				cfg.Site.Description = s
			case "image":
				cfg.Site.Image = s
			case "titleTemplate":
				cfg.Site.TitleTemplate = s
			case "twitter":
				cfg.Site.Twitter = s
			case "themeColor":
				cfg.Site.ThemeColor = s
			case "locale":
				cfg.Site.Locale = s
			case "icon":
				cfg.Site.Icon = s
			}
		}
	case "robots":
		m, ok := val.(map[string]interface{})
		if !ok {
			return fmt.Errorf("expected object, got %T", val)
		}
		for k, v := range m {
			s, _ := v.(string)
			switch k {
			case "allow":
				cfg.Robots.Allow = s
			case "disallow":
				cfg.Robots.Disallow = s
			case "sitemap":
				cfg.Robots.Sitemap = s
			}
		}
	case "runtime":
		if s, ok := val.(string); ok {
			cfg.Runtime = s
		}
	case "clientRuntime":
		m, ok := val.(map[string]interface{})
		if !ok {
			return fmt.Errorf("expected object, got %T", val)
		}
		if v, ok := m["exports"]; ok {
			s, ok := v.(string)
			if !ok {
				return fmt.Errorf("clientRuntime.exports: expected string, got %T", v)
			}
			cfg.ClientRuntime.Exports = s
		}
	case "tsBaseDir":
		if s, ok := val.(string); ok {
			cfg.TSBaseDir = s
		}
	case "pathAliases":
		if data, err := json.Marshal(val); err == nil {
			_ = cfg.PathAliases.UnmarshalJSON(data)
		}
	case "serverComponents":
		cfg.ServerComponents = configStrings(cfg.ServerComponents, val)
	case "runtimeComponents":
		cfg.RuntimeComponents = configStrings(cfg.RuntimeComponents, val)
	case "serverDirs":
		cfg.ServerDirs = configStrings(cfg.ServerDirs, val)
	case "cssImportRoots":
		cfg.CSSImportRoots = configStrings(cfg.CSSImportRoots, val)
	case "runtimeDirs":
		cfg.RuntimeDirs = configStrings(cfg.RuntimeDirs, val)
	case "hostFunctions":
		cfg.HostFunctions = configStrings(cfg.HostFunctions, val)
	case "hostDirs":
		cfg.HostDirs = configStrings(cfg.HostDirs, val)
	case "native":
		data, err := json.Marshal(val)
		if err != nil {
			return err
		}
		var nc NativeConfig
		if err := json.Unmarshal(data, &nc); err != nil {
			return fmt.Errorf("native: %w", err)
		}
		cfg.Native = &nc
	case "devServer":
		m, ok := val.(map[string]interface{})
		if !ok {
			return fmt.Errorf("expected object, got %T", val)
		}
		for k, v := range m {
			switch k {
			case "port":
				switch n := v.(type) {
				case int64:
					cfg.DevServer.Port = int(n)
				case float64:
					cfg.DevServer.Port = int(n)
				default:
					return fmt.Errorf("devServer.port: expected number, got %T", v)
				}
			case "open":
				b, ok := v.(bool)
				if !ok {
					return fmt.Errorf("devServer.open: expected boolean, got %T", v)
				}
				cfg.DevServer.Open = b
			case "overlay":
				b, ok := v.(bool)
				if !ok {
					return fmt.Errorf("devServer.overlay: expected boolean, got %T", v)
				}
				cfg.DevServer.Overlay = &b
			case "toolbar":
				b, ok := v.(bool)
				if !ok {
					return fmt.Errorf("devServer.toolbar: expected boolean, got %T", v)
				}
				cfg.DevServer.Toolbar = &b
			case "sourceLocations":
				b, ok := v.(bool)
				if !ok {
					return fmt.Errorf("devServer.sourceLocations: expected boolean, got %T", v)
				}
				cfg.DevServer.SourceLocations = b
			case "host":
				s, ok := v.(string)
				if !ok {
					return fmt.Errorf("devServer.host: expected string, got %T", v)
				}
				cfg.DevServer.Host = s
			case "editor":
				s, ok := v.(string)
				if !ok {
					return fmt.Errorf("devServer.editor: expected string, got %T", v)
				}
				cfg.DevServer.Editor = s
			case "proxy":
				m2, ok := v.(map[string]interface{})
				if !ok {
					return fmt.Errorf("devServer.proxy: expected object, got %T", v)
				}
				cfg.DevServer.Proxy = nil
				for pfx, tv := range m2 {
					s, ok := tv.(string)
					if !ok {
						return fmt.Errorf("devServer.proxy[%q]: expected string, got %T", pfx, tv)
					}
					if cfg.DevServer.Proxy == nil {
						cfg.DevServer.Proxy = map[string]string{}
					}
					cfg.DevServer.Proxy[pfx] = s
				}
			}
		}
	case "emitReact":
		// Deprecated no-op: React-to-krate transpilation is always enabled.
		// Accepted silently so existing configs keep loading without warnings.
	case "markdown":
		m, ok := val.(map[string]interface{})
		if !ok {
			return fmt.Errorf("expected object, got %T", val)
		}
		for k, v := range m {
			switch k {
			case "gfm":
				if b, ok := v.(bool); ok {
					cfg.Markdown.GFM = b
				}
			case "headingAnchors":
				if b, ok := v.(bool); ok {
					cfg.Markdown.HeadingAnchors = b
				}
			case "admonitions":
				if b, ok := v.(bool); ok {
					cfg.Markdown.Admonitions = b
				}
			case "codeHighlight":
				if b, ok := v.(bool); ok {
					cfg.Markdown.CodeHighlight = b
				}
			case "codeTheme":
				cfg.Markdown.SetCodeTheme(v)
			case "math":
				if b, ok := v.(bool); ok {
					cfg.Markdown.Math = b
				}
			case "mermaid":
				if b, ok := v.(bool); ok {
					cfg.Markdown.Mermaid = b
				}
			case "plugins":
				if arr, ok := v.([]interface{}); ok {
					cfg.Markdown.Plugins = interfaceStrings(arr)
				}
			}
		}
	case "goApi":
		m, ok := val.(map[string]interface{})
		if !ok {
			return fmt.Errorf("expected object, got %T", val)
		}
		for k, v := range m {
			switch k {
			case "enabled":
				if b, ok := v.(bool); ok {
					cfg.GoAPI.Enabled = &b
				}
			case "module":
				if s, ok := v.(string); ok {
					cfg.GoAPI.Module = s
				}
			case "tidy":
				if b, ok := v.(bool); ok {
					cfg.GoAPI.Tidy = &b
				}
			case "deps":
				arr, ok := v.([]interface{})
				if !ok {
					return fmt.Errorf("goApi.deps: expected array, got %T", v)
				}
				for _, item := range arr {
					om, ok := item.(map[string]interface{})
					if !ok {
						continue
					}
					var dep GoAPIDep
					if s, ok := om["path"].(string); ok {
						dep.Path = s
					}
					if s, ok := om["version"].(string); ok {
						dep.Version = s
					}
					cfg.GoAPI.Deps = append(cfg.GoAPI.Deps, dep)
				}
			case "replaces":
				arr, ok := v.([]interface{})
				if !ok {
					return fmt.Errorf("goApi.replaces: expected array, got %T", v)
				}
				for _, item := range arr {
					om, ok := item.(map[string]interface{})
					if !ok {
						continue
					}
					var rp GoAPIReplace
					if s, ok := om["from"].(string); ok {
						rp.From = s
					}
					if s, ok := om["to"].(string); ok {
						rp.To = s
					}
					cfg.GoAPI.Replaces = append(cfg.GoAPI.Replaces, rp)
				}
			}
		}
	case "go":
		m, ok := val.(map[string]interface{})
		if !ok {
			return fmt.Errorf("expected object, got %T", val)
		}
		for k, v := range m {
			switch k {
			case "enabled":
				if b, ok := v.(bool); ok {
					cfg.Go.Enabled = &b
				}
			case "module":
				if s, ok := v.(string); ok {
					cfg.Go.Module = s
				}
			case "tidy":
				if b, ok := v.(bool); ok {
					cfg.Go.Tidy = &b
				}
			case "apiEnabled":
				if b, ok := v.(bool); ok {
					cfg.Go.APIEnabled = &b
				}
			case "componentDirs", "apiDirs":
				arr, ok := v.([]interface{})
				if !ok {
					return fmt.Errorf("go.%s: expected array, got %T", k, v)
				}
				var dirs []string
				for _, item := range arr {
					if s, ok := item.(string); ok {
						dirs = append(dirs, s)
					}
				}
				if k == "componentDirs" {
					cfg.Go.ComponentDirs = dirs
				} else {
					cfg.Go.APIDirs = dirs
				}
			case "deps":
				arr, ok := v.([]interface{})
				if !ok {
					return fmt.Errorf("go.deps: expected array, got %T", v)
				}
				for _, item := range arr {
					om, ok := item.(map[string]interface{})
					if !ok {
						continue
					}
					var dep GoDep
					if s, ok := om["path"].(string); ok {
						dep.Path = s
					}
					if s, ok := om["version"].(string); ok {
						dep.Version = s
					}
					cfg.Go.Deps = append(cfg.Go.Deps, dep)
				}
			case "replaces":
				arr, ok := v.([]interface{})
				if !ok {
					return fmt.Errorf("go.replaces: expected array, got %T", v)
				}
				for _, item := range arr {
					om, ok := item.(map[string]interface{})
					if !ok {
						continue
					}
					var rp GoReplace
					if s, ok := om["from"].(string); ok {
						rp.From = s
					}
					if s, ok := om["to"].(string); ok {
						rp.To = s
					}
					cfg.Go.Replaces = append(cfg.Go.Replaces, rp)
				}
			case "exclude":
				arr, ok := v.([]interface{})
				if !ok {
					return fmt.Errorf("go.exclude: expected array, got %T", v)
				}
				for _, item := range arr {
					om, ok := item.(map[string]interface{})
					if !ok {
						continue
					}
					var ex GoExclude
					if s, ok := om["path"].(string); ok {
						ex.Path = s
					}
					if s, ok := om["version"].(string); ok {
						ex.Version = s
					}
					cfg.Go.Exclude = append(cfg.Go.Exclude, ex)
				}
			}
		}
	case "dce":
		m, ok := val.(map[string]interface{})
		if !ok {
			return fmt.Errorf("expected object, got %T", val)
		}
		for k, v := range m {
			switch k {
			case "css":
				if b, ok := v.(bool); ok {
					cfg.Dce.CSS = &b
				}
			case "js":
				if b, ok := v.(bool); ok {
					cfg.Dce.JS = &b
				}
			case "aggressive":
				if b, ok := v.(bool); ok {
					cfg.Dce.Aggressive = &b
				}
			}
		}
	case "fonts":
		m, ok := val.(map[string]interface{})
		if !ok {
			return fmt.Errorf("expected object, got %T", val)
		}
		for k, v := range m {
			switch k {
			case "preload":
				if b, ok := v.(bool); ok {
					cfg.Fonts.Preload = &b
				}
			case "display":
				if s, ok := v.(string); ok {
					cfg.Fonts.Display = s
				}
			case "preloadLimit":
				if n, ok := v.(float64); ok && n >= 0 {
					cfg.Fonts.PreloadLimit = int(n)
				}
			}
		}
	case "tailwind":
		m, ok := val.(map[string]interface{})
		if !ok {
			return fmt.Errorf("expected object, got %T", val)
		}
		for k, v := range m {
			switch k {
			case "enabled":
				if b, ok := v.(bool); ok {
					cfg.Tailwind.Enabled = b
					cfg.Tailwind.EnabledSet = true
				}
			case "scanDirs":
				arr, ok := v.([]interface{})
				if !ok {
					return fmt.Errorf("tailwind.scanDirs: expected array, got %T", v)
				}
				for _, item := range arr {
					if s, ok := item.(string); ok {
						cfg.Tailwind.ScanDirs = append(cfg.Tailwind.ScanDirs, s)
					}
				}
			case "content":
				switch cv := v.(type) {
				case []interface{}:
					for _, item := range cv {
						if s, ok := item.(string); ok {
							cfg.Tailwind.Content = append(cfg.Tailwind.Content, s)
						}
					}
				case map[string]interface{}:
					if files, ok := cv["files"].([]interface{}); ok {
						for _, item := range files {
							if s, ok := item.(string); ok {
								cfg.Tailwind.Content = append(cfg.Tailwind.Content, s)
							}
						}
					}
				}
			case "preflight":
				if b, ok := v.(bool); ok {
					cfg.Tailwind.Preflight = b
					cfg.Tailwind.PreflightSet = true
				}
			case "strict":
				if b, ok := v.(bool); ok {
					cfg.Tailwind.Strict = b
				}
			case "darkMode":
				if s, ok := v.(string); ok {
					cfg.Tailwind.DarkMode = s
				}
			case "executeConfig":
				if b, ok := v.(bool); ok {
					cfg.Tailwind.ExecuteConfig = b
				}
			}
		}
	case "highlight":
		m, ok := val.(map[string]interface{})
		if !ok {
			return fmt.Errorf("expected object, got %T", val)
		}
		for k, v := range m {
			if k == "languages" {
				switch l := v.(type) {
				case string:
					cfg.Highlight.Languages = StringList{l}
				case []interface{}:
					cfg.Highlight.Languages = StringList(interfaceStrings(l))
				}
			}
		}
	case "csp":
		m, ok := val.(map[string]interface{})
		if !ok {
			return fmt.Errorf("expected object, got %T", val)
		}
		for k, v := range m {
			switch k {
			case "enabled":
				if b, ok := v.(bool); ok {
					cfg.CSP.Enabled = b
				}
			case "directive":
				if s, ok := v.(string); ok {
					cfg.CSP.Directive = s
				}
			}
		}
	case "cache":
		m, ok := val.(map[string]interface{})
		if !ok {
			return fmt.Errorf("expected object, got %T", val)
		}
		for k, v := range m {
			switch k {
			case "adapter":
				if s, ok := v.(string); ok {
					cfg.Cache.Adapter = s
				}
			case "url":
				if s, ok := v.(string); ok {
					cfg.Cache.URL = s
				}
			case "urlEnv":
				if s, ok := v.(string); ok {
					cfg.Cache.URLEnv = s
				}
			case "prefix":
				if s, ok := v.(string); ok {
					cfg.Cache.Prefix = s
				}
			case "timeoutMs":
				switch n := v.(type) {
				case int64:
					cfg.Cache.TimeoutMs = int(n)
				case float64:
					cfg.Cache.TimeoutMs = int(n)
				}
			case "ttlSeconds":
				switch n := v.(type) {
				case int64:
					cfg.Cache.TTLSeconds = int(n)
				case float64:
					cfg.Cache.TTLSeconds = int(n)
				}
			case "options":
				if o, ok := v.(map[string]interface{}); ok {
					cfg.Cache.Options = o
				}
			}
		}
	case "ssr":
		m, ok := val.(map[string]interface{})
		if !ok {
			return fmt.Errorf("expected object, got %T", val)
		}
		for k, v := range m {
			switch k {
			case "rendererPort":
				switch n := v.(type) {
				case int64:
					cfg.SSR.RendererPort = int(n)
				case float64:
					cfg.SSR.RendererPort = int(n)
				}
			case "timeout":
				switch n := v.(type) {
				case int64:
					cfg.SSR.Timeout = int(n)
				case float64:
					cfg.SSR.Timeout = int(n)
				}
			case "maxCacheSize":
				switch n := v.(type) {
				case int64:
					cfg.SSR.MaxCacheSize = int(n)
				case float64:
					cfg.SSR.MaxCacheSize = int(n)
				}
			case "nodeHeapLimit":
				switch n := v.(type) {
				case int64:
					cfg.SSR.NodeHeapLimit = int(n)
				case float64:
					cfg.SSR.NodeHeapLimit = int(n)
				}
			case "cacheMemory":
				switch n := v.(type) {
				case int64:
					cfg.SSR.CacheMemory = int(n)
				case float64:
					cfg.SSR.CacheMemory = int(n)
				}
			case "middlewareRuntime":
				if s, ok := v.(string); ok {
					cfg.SSR.MiddlewareRuntime = s
				}
			case "apiRuntime":
				if s, ok := v.(string); ok {
					cfg.SSR.APIRuntime = s
				}
			case "scriptcStrict":
				if b, ok := v.(bool); ok {
					cfg.SSR.ScriptcStrict = b
				}
			case "apiWorkers":
				switch n := v.(type) {
				case int64:
					cfg.SSR.APIWorkers = int(n)
				case float64:
					cfg.SSR.APIWorkers = int(n)
				}
			case "apiRouteWorkers":
				routes, ok := v.(map[string]interface{})
				if !ok {
					return fmt.Errorf("ssr.apiRouteWorkers must be an object")
				}
				cfg.SSR.APIRouteWorkers = make(map[string]int, len(routes))
				for file, count := range routes {
					var n int
					switch x := count.(type) {
					case int64:
						n = int(x)
					case float64:
						if float64(int(x)) == x {
							n = int(x)
						}
					}
					if n < 1 {
						return fmt.Errorf("ssr.apiRouteWorkers[%q] must be a positive integer", file)
					}
					cfg.SSR.APIRouteWorkers[file] = n
				}
			case "apiIsolation":
				if b, ok := v.(bool); ok {
					cfg.SSR.APIIsolation = b
				}
			case "nodeWorkers":
				switch n := v.(type) {
				case int64:
					cfg.SSR.NodeWorkers = int(n)
				case float64:
					cfg.SSR.NodeWorkers = int(n)
				}
			case "ssrRuntime":
				if s, ok := v.(string); ok {
					cfg.SSR.SSRRuntime = s
				}
			case "rendererWorkers":
				switch n := v.(type) {
				case int64:
					cfg.SSR.RendererWorkers = int(n)
				case float64:
					cfg.SSR.RendererWorkers = int(n)
				}
			case "streaming":
				if b, ok := v.(bool); ok {
					cfg.SSR.Streaming = b
				}
			}
		}
	case "plugins":
		arr, ok := val.([]interface{})
		if !ok {
			return fmt.Errorf("expected array, got %T", val)
		}
		for i, item := range arr {
			m, ok := item.(map[string]interface{})
			if !ok {
				return fmt.Errorf("plugins[%d]: expected object, got %T", i, item)
			}
			pc := PluginConfig{}
			if name, ok := m["name"]; ok {
				if s, ok := name.(string); ok {
					pc.Name = s
				} else {
					return fmt.Errorf("plugins[%d].name: expected string, got %T", i, name)
				}
			}
			if mod, ok := m["module"]; ok {
				if s, ok := mod.(string); ok {
					pc.Module = s
				} else {
					return fmt.Errorf("plugins[%d].module: expected string, got %T", i, mod)
				}
			}
			if ord, ok := m["order"]; ok {
				if f, ok := ord.(float64); ok {
					pc.Order = int(f)
				} else {
					return fmt.Errorf("plugins[%d].order: expected number, got %T", i, ord)
				}
			}
			if opts, ok := m["options"]; ok {
				if m2, ok := opts.(map[string]interface{}); ok {
					pc.Options = m2
				} else {
					return fmt.Errorf("plugins[%d].options: expected object, got %T", i, opts)
				}
			}
			cfg.Plugins = append(cfg.Plugins, pc)
		}
	case "redirects":
		arr, ok := val.([]interface{})
		if !ok {
			return fmt.Errorf("expected array, got %T", val)
		}
		for i, item := range arr {
			m, ok := item.(map[string]interface{})
			if !ok {
				return fmt.Errorf("redirects[%d]: expected object, got %T", i, item)
			}
			rd := Redirect{}
			if s, ok := m["source"].(string); ok {
				rd.Source = s
			}
			if s, ok := m["destination"].(string); ok {
				rd.Destination = s
			}
			if b, ok := m["permanent"].(bool); ok {
				rd.Permanent = b
			}
			if v, ok := m["statusCode"]; ok && v != nil {
				n, isNum := v.(float64)
				if !isNum || !IsRedirectStatus(int(n)) || float64(int(n)) != n {
					return fmt.Errorf("redirects[%d].statusCode: expected 301, 302, 303, 307 or 308, got %v", i, v)
				}
				rd.StatusCode = int(n)
			}
			if b, ok := m["basePath"].(bool); ok {
				rd.BasePath = &b
			}
			if n, ok := m["statusCode"].(float64); ok {
				rd.StatusCode = int(n)
			}
			var err error
			if rd.Has, err = routeConditions(m["has"]); err != nil {
				return fmt.Errorf("redirects[%d].has: %w", i, err)
			}
			if rd.Missing, err = routeConditions(m["missing"]); err != nil {
				return fmt.Errorf("redirects[%d].missing: %w", i, err)
			}
			cfg.Redirects = append(cfg.Redirects, rd)
		}
	case "rewrites":
		arr, ok := val.([]interface{})
		if !ok {
			return fmt.Errorf("expected array, got %T", val)
		}
		for i, item := range arr {
			m, ok := item.(map[string]interface{})
			if !ok {
				return fmt.Errorf("rewrites[%d]: expected object, got %T", i, item)
			}
			rw := Rewrite{}
			if s, ok := m["source"].(string); ok {
				rw.Source = s
			}
			if s, ok := m["destination"].(string); ok {
				rw.Destination = s
			}
			var err error
			if rw.Has, err = routeConditions(m["has"]); err != nil {
				return fmt.Errorf("rewrites[%d].has: %w", i, err)
			}
			if rw.Missing, err = routeConditions(m["missing"]); err != nil {
				return fmt.Errorf("rewrites[%d].missing: %w", i, err)
			}
			cfg.Rewrites = append(cfg.Rewrites, rw)
		}
	case "content":
		m, ok := val.(map[string]interface{})
		if !ok {
			return fmt.Errorf("expected object, got %T", val)
		}
		cfg.Content = m
	case "checks":
		m, ok := val.(map[string]interface{})
		if !ok {
			return fmt.Errorf("expected object, got %T", val)
		}
		cfg.Checks = m
	case "i18n":
		m, ok := val.(map[string]interface{})
		if !ok {
			return fmt.Errorf("expected object, got %T", val)
		}
		if s, ok := m["defaultLocale"].(string); ok {
			cfg.I18n.DefaultLocale = s
		}
		if arr, ok := m["locales"].([]interface{}); ok {
			cfg.I18n.Locales = interfaceStrings(arr)
		}
		if mm, ok := m["localeLabels"].(map[string]interface{}); ok {
			cfg.I18n.LocaleLabels = interfaceStringMap(mm)
		}
		if s, ok := m["routing"].(string); ok {
			cfg.I18n.Routing = s
		}
	case "versions":
		m, ok := val.(map[string]interface{})
		if !ok {
			return fmt.Errorf("expected object, got %T", val)
		}
		if s, ok := m["current"].(string); ok {
			cfg.Versions.Current = s
		}
		if arr, ok := m["versions"].([]interface{}); ok {
			cfg.Versions.Versions = interfaceStrings(arr)
		}
		if mm, ok := m["labels"].(map[string]interface{}); ok {
			cfg.Versions.Labels = interfaceStringMap(mm)
		}
		if b, ok := m["banner"].(bool); ok {
			cfg.Versions.Banner = &b
		}
	case "output":
		s, ok := val.(string)
		if !ok {
			return fmt.Errorf("expected string, got %T", val)
		}
		cfg.Output = s
	default:
		// Keys without a dedicated case are applied by JSON round-trip, so a new
		// Config field needs no per-key switch entry here. Unknown keys are
		// ignored (and reported by UnknownKeyWarnings) for forward compatibility.
		data, err := json.Marshal(map[string]interface{}{key: val})
		if err != nil {
			return err
		}
		if err := json.Unmarshal(data, cfg); err != nil {
			return fmt.Errorf("%s: %w", key, err)
		}
	}
	return nil
}

// applyNormalizedKeys applies the keys whose Config fields are json:"-" because
// each accepts several forms. Decoding JSON alone would drop them.
func applyNormalizedKeys(data []byte, cfg *Config) error {
	var raw map[string]interface{}
	if err := json.Unmarshal(data, &raw); err != nil {
		return err
	}
	for _, key := range []string{"viewTransitions", "ppr"} {
		if val, ok := raw[key]; ok {
			if err := applyConfigProp(cfg, key, val); err != nil {
				return err
			}
		}
	}
	return nil
}

// routeConditions reads a has or missing array of { type, key, value }.
func routeConditions(v interface{}) ([]RouteCondition, error) {
	if v == nil {
		return nil, nil
	}
	data, err := json.Marshal(v)
	if err != nil {
		return nil, err
	}
	var out []RouteCondition
	if err := json.Unmarshal(data, &out); err != nil {
		return nil, fmt.Errorf("expected an array of { type, key, value } objects")
	}
	return out, nil
}
