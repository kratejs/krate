package jsvalue

import (
	"net/url"
	"strings"
)

// uspPairs is the ordered name/value list of a URLSearchParams.
type uspPairs struct{ names, values []string }

func (p *uspPairs) add(k, v string) {
	p.names = append(p.names, k)
	p.values = append(p.values, v)
}

func (p *uspPairs) remove(k string) {
	n, v := p.names[:0], p.values[:0]
	for i, name := range p.names {
		if name != k {
			n, v = append(n, name), append(v, p.values[i])
		}
	}
	p.names, p.values = n, v
}

// parseFormURLEncoded reads a query string as URLSearchParams does.
func parseFormURLEncoded(s string, p *uspPairs) {
	s = strings.TrimPrefix(s, "?")
	for _, part := range strings.Split(s, "&") {
		if part == "" {
			continue
		}
		k, v, _ := strings.Cut(part, "=")
		p.add(formUnescape(k), formUnescape(v))
	}
}

func formUnescape(s string) string {
	if out, err := url.QueryUnescape(s); err == nil {
		return out
	}
	// A malformed escape is kept as written, as in the browser.
	return strings.ReplaceAll(s, "+", " ")
}

// formEscape is the application/x-www-form-urlencoded serializer of
// URLSearchParams.toString.
func formEscape(s string) string {
	const hex = "0123456789ABCDEF"
	var b strings.Builder
	for i := 0; i < len(s); i++ {
		c := s[i]
		switch {
		case c >= 'a' && c <= 'z', c >= 'A' && c <= 'Z', c >= '0' && c <= '9', c == '*', c == '-', c == '.', c == '_':
			b.WriteByte(c)
		case c == ' ':
			b.WriteByte('+')
		default:
			b.WriteByte('%')
			b.WriteByte(hex[c>>4])
			b.WriteByte(hex[c&15])
		}
	}
	return b.String()
}

// urlSearchParamsCtor is the URLSearchParams class: built from a query
// string, an array of pairs, a plain object or another URLSearchParams.
func urlSearchParamsCtor() Value {
	f := Func("URLSearchParams", func([]Value) Value {
		return Unsupported("TypeError: Constructor URLSearchParams requires 'new'")
	})
	f.fn.Construct = func(args []Value) Value {
		init := arg(args, 0)
		if init.IsUnknown() {
			return init
		}
		p := &uspPairs{}
		switch {
		case init.IsNullish():
		case init.kind == KindString:
			parseFormURLEncoded(init.s, p)
		case init.IsArray():
			for _, pair := range init.Elems() {
				if pair.IsUnknown() {
					return pair
				}
				if !pair.IsArray() || len(pair.Elems()) != 2 {
					return Unsupported("TypeError: URLSearchParams pair must have two items")
				}
				k, v := pair.Elems()[0].ToPrimitive(), pair.Elems()[1].ToPrimitive()
				if k.IsUnknown() {
					return k
				}
				if v.IsUnknown() {
					return v
				}
				p.add(k.ToString(), v.ToString())
			}
		case init.IsObject():
			if src, ok := init.Get(uspMarker); ok && src.kind == KindString {
				parseFormURLEncoded(src.s, p)
				break
			}
			for _, k := range init.Keys() {
				v, _ := init.Get(k)
				v = v.ToPrimitive()
				if v.IsUnknown() {
					return v
				}
				p.add(k, v.ToString())
			}
		default:
			pv := init.ToPrimitive()
			if pv.IsUnknown() {
				return pv
			}
			parseFormURLEncoded(pv.ToString(), p)
		}
		return urlSearchParamsObject(p)
	}
	return f
}

// uspMarker keys the serialized form of a URLSearchParams, read when one is
// copied into another.
const uspMarker = "__krate_search_params"

func urlSearchParamsObject(p *uspPairs) Value {
	o := NewObject()
	str := func(args []Value, i int) (string, Value, bool) {
		a := arg(args, i).ToPrimitive()
		if a.IsUnknown() {
			return "", a, false
		}
		return a.ToString(), Value{}, true
	}
	serialize := func() string {
		parts := make([]string, len(p.names))
		for i := range p.names {
			parts[i] = formEscape(p.names[i]) + "=" + formEscape(p.values[i])
		}
		return strings.Join(parts, "&")
	}
	sync := func() {
		o.Set(uspMarker, String(serialize()))
		o.Set("size", Number(float64(len(p.names))))
	}
	o.Set("get", Func("get", func(args []Value) Value {
		k, u, ok := str(args, 0)
		if !ok {
			return u
		}
		for i, n := range p.names {
			if n == k {
				return String(p.values[i])
			}
		}
		return Null()
	}))
	o.Set("getAll", Func("getAll", func(args []Value) Value {
		k, u, ok := str(args, 0)
		if !ok {
			return u
		}
		var out []Value
		for i, n := range p.names {
			if n == k {
				out = append(out, String(p.values[i]))
			}
		}
		return ArrayOf(out)
	}))
	o.Set("has", Func("has", func(args []Value) Value {
		k, u, ok := str(args, 0)
		if !ok {
			return u
		}
		for _, n := range p.names {
			if n == k {
				return Bool(true)
			}
		}
		return Bool(false)
	}))
	o.Set("append", Func("append", func(args []Value) Value {
		k, u, ok := str(args, 0)
		if !ok {
			return u
		}
		v, u, ok := str(args, 1)
		if !ok {
			return u
		}
		p.add(k, v)
		sync()
		return Undefined()
	}))
	o.Set("set", Func("set", func(args []Value) Value {
		k, u, ok := str(args, 0)
		if !ok {
			return u
		}
		v, u, ok := str(args, 1)
		if !ok {
			return u
		}
		at := -1
		for i, n := range p.names {
			if n == k {
				at = i
				break
			}
		}
		if at < 0 {
			p.add(k, v)
		} else {
			p.values[at] = v
			rest := &uspPairs{names: p.names[at+1:], values: p.values[at+1:]}
			rest.remove(k)
			p.names = append(p.names[:at+1], rest.names...)
			p.values = append(p.values[:at+1], rest.values...)
		}
		sync()
		return Undefined()
	}))
	o.Set("delete", Func("delete", func(args []Value) Value {
		k, u, ok := str(args, 0)
		if !ok {
			return u
		}
		p.remove(k)
		sync()
		return Undefined()
	}))
	o.Set("forEach", Func("forEach", func(args []Value) Value {
		fn := arg(args, 0)
		if !fn.IsFunction() {
			return unknownOr(fn, "URLSearchParams.forEach callback is not a function")
		}
		names, values := append([]string(nil), p.names...), append([]string(nil), p.values...)
		for i := range names {
			if r := fn.Call(String(values[i]), String(names[i]), o); r.IsUnknown() {
				return r
			}
		}
		return Undefined()
	}))
	list := func(f func(i int) Value) Value {
		out := make([]Value, len(p.names))
		for i := range p.names {
			out[i] = f(i)
		}
		return ArrayOf(out)
	}
	o.Set("keys", Func("keys", func([]Value) Value { return list(func(i int) Value { return String(p.names[i]) }) }))
	o.Set("values", Func("values", func([]Value) Value { return list(func(i int) Value { return String(p.values[i]) }) }))
	o.Set("entries", Func("entries", func([]Value) Value {
		return list(func(i int) Value { return NewArray(String(p.names[i]), String(p.values[i])) })
	}))
	o.Set("toString", Func("toString", func([]Value) Value { return String(serialize()) }))
	sync()
	return o
}
