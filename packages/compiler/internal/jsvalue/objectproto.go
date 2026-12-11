package jsvalue

import "strconv"

// objectPrototype is the build-time Object.prototype. It carries only the
// methods compiled helpers borrow through .call (esbuild's __spreadValues
// and __objRest use hasOwnProperty and propertyIsEnumerable this way).
func objectPrototype() Value {
	p := NewObject()
	p.obj.builtin = "Object.prototype"
	p.Set("hasOwnProperty", borrowedMethod("hasOwnProperty", func(this, key Value) Value {
		return Bool(hasOwn(this, key, false))
	}))
	p.Set("propertyIsEnumerable", borrowedMethod("propertyIsEnumerable", func(this, key Value) Value {
		return Bool(hasOwn(this, key, true))
	}))
	return p
}

// borrowedMethod is a prototype method that runs only through .call or
// .apply, which name the receiver explicitly.
func borrowedMethod(name string, f func(this, key Value) Value) Value {
	run := func(this Value, args []Value) Value {
		key := arg(args, 0)
		if this.IsUnknown() {
			return this
		}
		if key.IsUnknown() {
			return key
		}
		if this.IsNullish() {
			return Unsupported("TypeError: Object.prototype." + name + " called on " + this.ToString())
		}
		return f(this, key)
	}
	fn := Func(name, func([]Value) Value {
		return Unsupported("Object.prototype." + name + " called without a receiver")
	})
	fn.fn.Builtin = true
	fn.fn.Props = map[string]Value{
		"call": Func("call", func(args []Value) Value {
			var rest []Value
			if len(args) > 1 {
				rest = args[1:]
			}
			return run(arg(args, 0), rest)
		}),
		"apply": Func("apply", func(args []Value) Value {
			list := arg(args, 1)
			if list.IsUnknown() {
				return list
			}
			var rest []Value
			if list.kind == KindArray {
				rest = list.Elems()
			} else if !list.IsNullish() {
				return Unsupported("Object.prototype." + name + ".apply with a non-array argument list")
			}
			return run(arg(args, 0), rest)
		}),
	}
	return fn
}

// defineDataProperty is Object.defineProperty for a plain enumerable data
// property (what esbuild's __defNormalProp defines). Accessors and hidden
// properties have no build-time form.
func defineDataProperty(args []Value) Value {
	target, key, desc := arg(args, 0), arg(args, 1), arg(args, 2)
	for _, a := range []Value{target, key, desc} {
		if a.IsUnknown() {
			return a
		}
	}
	if target.kind != KindObject || target.obj.builtin != "" {
		return Unsupported("Object.defineProperty on a " + target.Kind().String())
	}
	if desc.kind != KindObject {
		return Unsupported("Object.defineProperty with a non-object descriptor")
	}
	for _, k := range []string{"get", "set"} {
		if _, ok := desc.Get(k); ok {
			return Unsupported("Object.defineProperty with an accessor")
		}
	}
	if e, _ := desc.Get("enumerable"); !e.ToBoolean() {
		return Unsupported("Object.defineProperty of a non-enumerable property")
	}
	v, _ := desc.Get("value")
	target.Set(key.ToPrimitive().ToString(), v)
	return target
}

// hasOwn reports whether key is an own property of v. With enumerable it
// leaves out the own properties JS does not enumerate (length).
func hasOwn(v, key Value, enumerable bool) bool {
	k := key.ToPrimitive().ToString()
	switch v.kind {
	case KindObject:
		_, ok := v.Get(k)
		return ok
	case KindArray:
		if k == "length" {
			return !enumerable
		}
		if isArrayIndex(k) {
			i, _ := strconv.Atoi(k)
			return i < len(v.Elems())
		}
		if v.arr != nil && v.arr.Props != nil {
			_, ok := (Value{kind: KindObject, obj: v.arr.Props}).Get(k)
			return ok
		}
	case KindString:
		if k == "length" {
			return !enumerable
		}
		if isArrayIndex(k) {
			i, _ := strconv.Atoi(k)
			return i < len(units(v.s))
		}
	case KindFunction:
		if v.fn != nil {
			_, ok := v.fn.Props[k]
			return ok
		}
	}
	return false
}

// maxFresh bounds the objects Interp.fresh records; past it delete without
// InPlace is left to the browser.
const maxFresh = 1 << 16

func (in *Interp) markFresh(o *Object) {
	if in.fresh == nil {
		in.fresh = make(map[*Object]struct{})
	}
	if len(in.fresh) < maxFresh {
		in.fresh[o] = struct{}{}
	}
}

func (in *Interp) isFresh(v Value) bool {
	if v.kind != KindObject || v.obj == nil {
		return false
	}
	_, ok := in.fresh[v.obj]
	return ok
}
