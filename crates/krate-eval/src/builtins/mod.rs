//! Builtin functions and objects.
//!
//! Builtins are identified by small `Copy` enums, so `[].map === [].map`
//! holds and the tables are immutable statics shared by every thread.
//! Property lookups on builtins distinguish "implemented", "exists in the
//! engine but not implemented here" (decline) and "absent" (undefined), using
//! the complete own-property lists of the real prototypes.

pub(crate) mod array;
pub(crate) mod collections;
pub(crate) mod date;
pub(crate) mod global;
mod intl;
pub(crate) mod json;
pub(crate) mod math;
pub(crate) mod object;
pub(crate) mod regexp;
pub(crate) mod string;

use crate::interp::{Evaluator, R};
use crate::value::{JsStr, Value};

/// Error constructors.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ErrorKind {
    Error,
    TypeError,
    RangeError,
    SyntaxError,
    ReferenceError,
    EvalError,
    UriError,
}

impl ErrorKind {
    pub fn name(self) -> &'static str {
        match self {
            ErrorKind::Error => "Error",
            ErrorKind::TypeError => "TypeError",
            ErrorKind::RangeError => "RangeError",
            ErrorKind::SyntaxError => "SyntaxError",
            ErrorKind::ReferenceError => "ReferenceError",
            ErrorKind::EvalError => "EvalError",
            ErrorKind::UriError => "URIError",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Category {
    Global,
    Object,
    Array,
    String,
    Number,
    Math,
    Json,
    Date,
    Collection,
    RegExp,
    Function,
    Iterator,
    Intl,
}

macro_rules! natives {
    ($($v:ident => $cat:ident, $name:literal, $len:literal;)*) => {
        /// A builtin function.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Native { $($v),* }

        impl Native {
            /// The function's `name`.
            pub fn name(self) -> &'static str {
                match self { $(Native::$v => $name),* }
            }

            /// The function's `length`.
            pub fn length(self) -> u32 {
                match self { $(Native::$v => $len),* }
            }

            pub(crate) fn category(self) -> Category {
                match self { $(Native::$v => Category::$cat),* }
            }
        }
    };
}

natives! {
    ParseInt => Global, "parseInt", 2;
    ParseFloat => Global, "parseFloat", 1;
    IsNaN => Global, "isNaN", 1;
    IsFinite => Global, "isFinite", 1;
    EncodeUriComponent => Global, "encodeURIComponent", 1;
    EncodeUri => Global, "encodeURI", 1;
    DecodeUriComponent => Global, "decodeURIComponent", 1;
    DecodeUri => Global, "decodeURI", 1;
    StringCtor => Global, "String", 1;
    NumberCtor => Global, "Number", 1;
    BooleanCtor => Global, "Boolean", 1;
    BigIntCtor => Global, "BigInt", 1;
    ErrorCtor => Global, "Error", 1;
    TypeErrorCtor => Global, "TypeError", 1;
    RangeErrorCtor => Global, "RangeError", 1;
    SyntaxErrorCtor => Global, "SyntaxError", 1;
    ReferenceErrorCtor => Global, "ReferenceError", 1;
    EvalErrorCtor => Global, "EvalError", 1;
    UriErrorCtor => Global, "URIError", 1;
    ErrorProtoToString => Global, "toString", 0;
    BooleanProtoToString => Global, "toString", 0;
    BooleanProtoValueOf => Global, "valueOf", 0;
    BigIntProtoToString => Global, "toString", 0;
    BigIntProtoValueOf => Global, "valueOf", 0;

    ObjectCtor => Object, "Object", 1;
    ObjectKeys => Object, "keys", 1;
    ObjectValues => Object, "values", 1;
    ObjectEntries => Object, "entries", 1;
    ObjectFromEntries => Object, "fromEntries", 1;
    ObjectAssign => Object, "assign", 2;
    ObjectFreeze => Object, "freeze", 1;
    ObjectIsFrozen => Object, "isFrozen", 1;
    ObjectCreate => Object, "create", 2;
    ObjectGetPrototypeOf => Object, "getPrototypeOf", 1;
    ObjectHasOwn => Object, "hasOwn", 2;
    ObjectGetOwnPropertyNames => Object, "getOwnPropertyNames", 1;
    ObjectIs => Object, "is", 2;
    ObjectDefineProperty => Object, "defineProperty", 3;
    ObjectGroupBy => Object, "groupBy", 2;
    ObjProtoHasOwnProperty => Object, "hasOwnProperty", 1;
    ObjProtoIsPrototypeOf => Object, "isPrototypeOf", 1;
    ObjProtoPropertyIsEnumerable => Object, "propertyIsEnumerable", 1;
    ObjProtoToString => Object, "toString", 0;
    ObjProtoValueOf => Object, "valueOf", 0;

    ArrayCtor => Array, "Array", 1;
    ArrayIsArray => Array, "isArray", 1;
    ArrayFrom => Array, "from", 1;
    ArrayOf => Array, "of", 0;
    ArrayAt => Array, "at", 1;
    ArrayConcat => Array, "concat", 1;
    ArrayEntries => Array, "entries", 0;
    ArrayEvery => Array, "every", 1;
    ArrayFill => Array, "fill", 1;
    ArrayFilter => Array, "filter", 1;
    ArrayFind => Array, "find", 1;
    ArrayFindIndex => Array, "findIndex", 1;
    ArrayFindLast => Array, "findLast", 1;
    ArrayFindLastIndex => Array, "findLastIndex", 1;
    ArrayFlat => Array, "flat", 0;
    ArrayFlatMap => Array, "flatMap", 1;
    ArrayForEach => Array, "forEach", 1;
    ArrayIncludes => Array, "includes", 1;
    ArrayIndexOf => Array, "indexOf", 1;
    ArrayJoin => Array, "join", 1;
    ArrayKeys => Array, "keys", 0;
    ArrayLastIndexOf => Array, "lastIndexOf", 1;
    ArrayMap => Array, "map", 1;
    ArrayPop => Array, "pop", 0;
    ArrayPush => Array, "push", 1;
    ArrayReduce => Array, "reduce", 1;
    ArrayReduceRight => Array, "reduceRight", 1;
    ArrayReverse => Array, "reverse", 0;
    ArrayShift => Array, "shift", 0;
    ArraySlice => Array, "slice", 2;
    ArraySome => Array, "some", 1;
    ArraySort => Array, "sort", 1;
    ArraySplice => Array, "splice", 2;
    ArrayToReversed => Array, "toReversed", 0;
    ArrayToSorted => Array, "toSorted", 1;
    ArrayToSpliced => Array, "toSpliced", 2;
    ArrayToString => Array, "toString", 0;
    ArrayUnshift => Array, "unshift", 1;
    ArrayValues => Array, "values", 0;
    ArrayWith => Array, "with", 2;

    StringFromCharCode => String, "fromCharCode", 1;
    StringFromCodePoint => String, "fromCodePoint", 1;
    StringRaw => String, "raw", 1;
    StrAt => String, "at", 1;
    StrCharAt => String, "charAt", 1;
    StrCharCodeAt => String, "charCodeAt", 1;
    StrCodePointAt => String, "codePointAt", 1;
    StrConcat => String, "concat", 1;
    StrEndsWith => String, "endsWith", 1;
    StrIncludes => String, "includes", 1;
    StrIndexOf => String, "indexOf", 1;
    StrIsWellFormed => String, "isWellFormed", 0;
    StrLastIndexOf => String, "lastIndexOf", 1;
    StrMatch => String, "match", 1;
    StrMatchAll => String, "matchAll", 1;
    StrNormalize => String, "normalize", 0;
    StrPadEnd => String, "padEnd", 1;
    StrPadStart => String, "padStart", 1;
    StrRepeat => String, "repeat", 1;
    StrReplace => String, "replace", 2;
    StrReplaceAll => String, "replaceAll", 2;
    StrSearch => String, "search", 1;
    StrSlice => String, "slice", 2;
    StrSplit => String, "split", 2;
    StrStartsWith => String, "startsWith", 1;
    StrSubstr => String, "substr", 2;
    StrSubstring => String, "substring", 2;
    StrToLowerCase => String, "toLowerCase", 0;
    StrToString => String, "toString", 0;
    StrToUpperCase => String, "toUpperCase", 0;
    StrToWellFormed => String, "toWellFormed", 0;
    StrTrim => String, "trim", 0;
    StrTrimEnd => String, "trimEnd", 0;
    StrTrimStart => String, "trimStart", 0;
    StrValueOf => String, "valueOf", 0;

    NumberIsNaN => Number, "isNaN", 1;
    NumberIsFinite => Number, "isFinite", 1;
    NumberIsInteger => Number, "isInteger", 1;
    NumberIsSafeInteger => Number, "isSafeInteger", 1;
    NumToString => Number, "toString", 1;
    NumToFixed => Number, "toFixed", 1;
    NumToExponential => Number, "toExponential", 1;
    NumToPrecision => Number, "toPrecision", 1;
    NumValueOf => Number, "valueOf", 0;
    NumToLocaleString => Intl, "toLocaleString", 0;

    NumberFormatCtor => Intl, "NumberFormat", 0;
    NumberFormatGet => Intl, "get format", 0;
    NumberFormatFormat => Intl, "", 1;

    MathAbs => Math, "abs", 1;
    MathCeil => Math, "ceil", 1;
    MathFloor => Math, "floor", 1;
    MathRound => Math, "round", 1;
    MathTrunc => Math, "trunc", 1;
    MathSign => Math, "sign", 1;
    MathSqrt => Math, "sqrt", 1;
    MathMax => Math, "max", 2;
    MathMin => Math, "min", 2;
    MathPow => Math, "pow", 2;
    MathHypot => Math, "hypot", 2;
    MathFround => Math, "fround", 1;
    MathClz32 => Math, "clz32", 1;
    MathImul => Math, "imul", 2;

    JsonParse => Json, "parse", 2;
    JsonStringify => Json, "stringify", 3;

    DateCtor => Date, "Date", 7;
    DateNow => Date, "now", 0;
    DateUtc => Date, "UTC", 7;
    DateParse => Date, "parse", 1;
    DateGetTime => Date, "getTime", 0;
    DateValueOf => Date, "valueOf", 0;
    DateGetFullYear => Date, "getFullYear", 0;
    DateGetMonth => Date, "getMonth", 0;
    DateGetDate => Date, "getDate", 0;
    DateGetDay => Date, "getDay", 0;
    DateGetHours => Date, "getHours", 0;
    DateGetMinutes => Date, "getMinutes", 0;
    DateGetSeconds => Date, "getSeconds", 0;
    DateGetMilliseconds => Date, "getMilliseconds", 0;
    DateGetUtcFullYear => Date, "getUTCFullYear", 0;
    DateGetUtcMonth => Date, "getUTCMonth", 0;
    DateGetUtcDate => Date, "getUTCDate", 0;
    DateGetUtcDay => Date, "getUTCDay", 0;
    DateGetUtcHours => Date, "getUTCHours", 0;
    DateGetUtcMinutes => Date, "getUTCMinutes", 0;
    DateGetUtcSeconds => Date, "getUTCSeconds", 0;
    DateGetUtcMilliseconds => Date, "getUTCMilliseconds", 0;
    DateGetTimezoneOffset => Date, "getTimezoneOffset", 0;
    DateSetTime => Date, "setTime", 1;
    DateSetFullYear => Date, "setFullYear", 3;
    DateSetMonth => Date, "setMonth", 2;
    DateSetDate => Date, "setDate", 1;
    DateSetHours => Date, "setHours", 4;
    DateSetMinutes => Date, "setMinutes", 3;
    DateSetSeconds => Date, "setSeconds", 2;
    DateSetMilliseconds => Date, "setMilliseconds", 1;
    DateSetUtcFullYear => Date, "setUTCFullYear", 3;
    DateSetUtcMonth => Date, "setUTCMonth", 2;
    DateSetUtcDate => Date, "setUTCDate", 1;
    DateSetUtcHours => Date, "setUTCHours", 4;
    DateSetUtcMinutes => Date, "setUTCMinutes", 3;
    DateSetUtcSeconds => Date, "setUTCSeconds", 2;
    DateSetUtcMilliseconds => Date, "setUTCMilliseconds", 1;
    DateToIsoString => Date, "toISOString", 0;
    DateToJson => Date, "toJSON", 1;
    DateToString => Date, "toString", 0;
    DateToDateString => Date, "toDateString", 0;
    DateToTimeString => Date, "toTimeString", 0;
    DateToUtcString => Date, "toUTCString", 0;

    MapCtor => Collection, "Map", 0;
    SetCtor => Collection, "Set", 0;
    MapGet => Collection, "get", 1;
    MapSet => Collection, "set", 2;
    MapHas => Collection, "has", 1;
    MapDelete => Collection, "delete", 1;
    MapClear => Collection, "clear", 0;
    MapForEach => Collection, "forEach", 1;
    MapKeys => Collection, "keys", 0;
    MapValues => Collection, "values", 0;
    MapEntries => Collection, "entries", 0;
    MapSize => Collection, "get size", 0;
    SetAdd => Collection, "add", 1;
    SetHas => Collection, "has", 1;
    SetDelete => Collection, "delete", 1;
    SetClear => Collection, "clear", 0;
    SetForEach => Collection, "forEach", 1;
    SetValues => Collection, "values", 0;
    SetEntries => Collection, "entries", 0;
    SetSize => Collection, "get size", 0;

    RegExpCtor => RegExp, "RegExp", 2;
    RegExpExec => RegExp, "exec", 1;
    RegExpTest => RegExp, "test", 1;
    RegExpToString => RegExp, "toString", 0;
    RegExpSource => RegExp, "get source", 0;
    RegExpFlags => RegExp, "get flags", 0;
    RegExpGlobal => RegExp, "get global", 0;
    RegExpIgnoreCase => RegExp, "get ignoreCase", 0;
    RegExpMultiline => RegExp, "get multiline", 0;
    RegExpDotAll => RegExp, "get dotAll", 0;
    RegExpUnicode => RegExp, "get unicode", 0;
    RegExpUnicodeSets => RegExp, "get unicodeSets", 0;
    RegExpSticky => RegExp, "get sticky", 0;
    RegExpHasIndices => RegExp, "get hasIndices", 0;

    FuncCall => Function, "call", 1;
    FuncApply => Function, "apply", 2;
    FuncBind => Function, "bind", 1;

    IterNext => Iterator, "next", 0;
    IterToArray => Iterator, "toArray", 0;
    IterForEach => Iterator, "forEach", 1;
    IterReduce => Iterator, "reduce", 1;
    IterSome => Iterator, "some", 1;
    IterEvery => Iterator, "every", 1;
    IterFind => Iterator, "find", 1;
}

impl Native {
    /// True for functions that can be used with `new`.
    pub fn is_constructor(self) -> bool {
        matches!(
            self,
            Native::ObjectCtor
                | Native::ArrayCtor
                | Native::StringCtor
                | Native::NumberCtor
                | Native::BooleanCtor
                | Native::DateCtor
                | Native::MapCtor
                | Native::SetCtor
                | Native::RegExpCtor
                | Native::NumberFormatCtor
                | Native::ErrorCtor
                | Native::TypeErrorCtor
                | Native::RangeErrorCtor
                | Native::SyntaxErrorCtor
                | Native::ReferenceErrorCtor
                | Native::EvalErrorCtor
                | Native::UriErrorCtor
        )
    }

    pub(crate) fn error_kind(self) -> Option<ErrorKind> {
        Some(match self {
            Native::ErrorCtor => ErrorKind::Error,
            Native::TypeErrorCtor => ErrorKind::TypeError,
            Native::RangeErrorCtor => ErrorKind::RangeError,
            Native::SyntaxErrorCtor => ErrorKind::SyntaxError,
            Native::ReferenceErrorCtor => ErrorKind::ReferenceError,
            Native::EvalErrorCtor => ErrorKind::EvalError,
            Native::UriErrorCtor => ErrorKind::UriError,
            _ => return None,
        })
    }
}

pub(crate) fn error_ctor(kind: ErrorKind) -> Native {
    match kind {
        ErrorKind::Error => Native::ErrorCtor,
        ErrorKind::TypeError => Native::TypeErrorCtor,
        ErrorKind::RangeError => Native::RangeErrorCtor,
        ErrorKind::SyntaxError => Native::SyntaxErrorCtor,
        ErrorKind::ReferenceError => Native::ReferenceErrorCtor,
        ErrorKind::EvalError => Native::EvalErrorCtor,
        ErrorKind::UriError => Native::UriErrorCtor,
    }
}

/// A builtin object that is not a function.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Intrinsic {
    Math,
    Json,
    Intl,
    NumberFormatPrototype,
    ObjectPrototype,
    ArrayPrototype,
    StringPrototype,
    NumberPrototype,
    BooleanPrototype,
    BigIntPrototype,
    FunctionPrototype,
    DatePrototype,
    MapPrototype,
    SetPrototype,
    RegExpPrototype,
    ErrorPrototype(ErrorKind),
    IteratorPrototype,
    ArrayIteratorPrototype,
    MapIteratorPrototype,
    SetIteratorPrototype,
    StringIteratorPrototype,
    RegExpStringIteratorPrototype,
}

/// The result of a property lookup on a builtin.
pub(crate) enum Lookup<'a> {
    Value(Value<'a>),
    /// An accessor implemented by a native getter, called with the receiver.
    Getter(Native),
    /// Not an own property: continue with the prototype.
    NotOwn,
    /// The engine has this property but the evaluator does not model it.
    Decline,
}

fn num<'a>(n: f64) -> Lookup<'a> {
    Lookup::Value(Value::Number(n))
}

fn f<'a>(n: Native) -> Lookup<'a> {
    Lookup::Value(Value::Native(n))
}

/// Own properties of builtin functions (statics, `name`, `length`,
/// `prototype`). Anything else declines: engines add statics over time.
pub(crate) fn native_own<'a>(n: Native, key: &str) -> Lookup<'a> {
    match key {
        "name" => return Lookup::Value(Value::str(n.name())),
        "length" => return num(f64::from(n.length())),
        _ => {}
    }
    use Native as N;
    match (n, key) {
        (N::ObjectCtor, "prototype") => Lookup::Value(Value::Intrinsic(Intrinsic::ObjectPrototype)),
        (N::ObjectCtor, "keys") => f(N::ObjectKeys),
        (N::ObjectCtor, "values") => f(N::ObjectValues),
        (N::ObjectCtor, "entries") => f(N::ObjectEntries),
        (N::ObjectCtor, "fromEntries") => f(N::ObjectFromEntries),
        (N::ObjectCtor, "assign") => f(N::ObjectAssign),
        (N::ObjectCtor, "freeze") => f(N::ObjectFreeze),
        (N::ObjectCtor, "isFrozen") => f(N::ObjectIsFrozen),
        (N::ObjectCtor, "create") => f(N::ObjectCreate),
        (N::ObjectCtor, "getPrototypeOf") => f(N::ObjectGetPrototypeOf),
        (N::ObjectCtor, "hasOwn") => f(N::ObjectHasOwn),
        (N::ObjectCtor, "getOwnPropertyNames") => f(N::ObjectGetOwnPropertyNames),
        (N::ObjectCtor, "is") => f(N::ObjectIs),
        (N::ObjectCtor, "defineProperty") => f(N::ObjectDefineProperty),
        (N::ObjectCtor, "groupBy") => f(N::ObjectGroupBy),
        (N::ArrayCtor, "prototype") => Lookup::Value(Value::Intrinsic(Intrinsic::ArrayPrototype)),
        (N::ArrayCtor, "isArray") => f(N::ArrayIsArray),
        (N::ArrayCtor, "from") => f(N::ArrayFrom),
        (N::ArrayCtor, "of") => f(N::ArrayOf),
        (N::StringCtor, "prototype") => Lookup::Value(Value::Intrinsic(Intrinsic::StringPrototype)),
        (N::StringCtor, "fromCharCode") => f(N::StringFromCharCode),
        (N::StringCtor, "fromCodePoint") => f(N::StringFromCodePoint),
        (N::StringCtor, "raw") => f(N::StringRaw),
        (N::NumberCtor, "prototype") => Lookup::Value(Value::Intrinsic(Intrinsic::NumberPrototype)),
        (N::NumberCtor, "isNaN") => f(N::NumberIsNaN),
        (N::NumberCtor, "isFinite") => f(N::NumberIsFinite),
        (N::NumberCtor, "isInteger") => f(N::NumberIsInteger),
        (N::NumberCtor, "isSafeInteger") => f(N::NumberIsSafeInteger),
        (N::NumberCtor, "parseFloat") => f(N::ParseFloat),
        (N::NumberCtor, "parseInt") => f(N::ParseInt),
        (N::NumberCtor, "MAX_VALUE") => num(f64::MAX),
        (N::NumberCtor, "MIN_VALUE") => num(5e-324),
        (N::NumberCtor, "NaN") => num(f64::NAN),
        (N::NumberCtor, "NEGATIVE_INFINITY") => num(f64::NEG_INFINITY),
        (N::NumberCtor, "POSITIVE_INFINITY") => num(f64::INFINITY),
        (N::NumberCtor, "MAX_SAFE_INTEGER") => num(9007199254740991.0),
        (N::NumberCtor, "MIN_SAFE_INTEGER") => num(-9007199254740991.0),
        (N::NumberCtor, "EPSILON") => num(f64::EPSILON),
        (N::BooleanCtor, "prototype") => {
            Lookup::Value(Value::Intrinsic(Intrinsic::BooleanPrototype))
        }
        (N::BigIntCtor, "prototype") => Lookup::Value(Value::Intrinsic(Intrinsic::BigIntPrototype)),
        (N::DateCtor, "prototype") => Lookup::Value(Value::Intrinsic(Intrinsic::DatePrototype)),
        (N::DateCtor, "now") => f(N::DateNow),
        (N::DateCtor, "UTC") => f(N::DateUtc),
        (N::DateCtor, "parse") => f(N::DateParse),
        (N::MapCtor, "prototype") => Lookup::Value(Value::Intrinsic(Intrinsic::MapPrototype)),
        (N::SetCtor, "prototype") => Lookup::Value(Value::Intrinsic(Intrinsic::SetPrototype)),
        (N::RegExpCtor, "prototype") => Lookup::Value(Value::Intrinsic(Intrinsic::RegExpPrototype)),
        (n, "prototype") if n.error_kind().is_some() => Lookup::Value(Value::Intrinsic(
            Intrinsic::ErrorPrototype(n.error_kind().unwrap_or(ErrorKind::Error)),
        )),
        // Inherited from Function.prototype.
        (_, "call" | "apply" | "bind" | "toString" | "constructor") => Lookup::NotOwn,
        _ => Lookup::Decline,
    }
}

const MATH_KEYS: &[&str] = &[
    "abs", "acos", "acosh", "asin", "asinh", "atan", "atanh", "atan2", "ceil", "cbrt", "expm1",
    "clz32", "cos", "cosh", "exp", "floor", "fround", "hypot", "imul", "log", "log1p", "log2",
    "log10", "max", "min", "pow", "random", "round", "sign", "sin", "sinh", "sqrt", "tan", "tanh",
    "trunc", "E", "LN10", "LN2", "LOG10E", "LOG2E", "PI", "SQRT1_2", "SQRT2", "f16round",
];
const OBJECT_PROTO_KEYS: &[&str] = &[
    "constructor",
    "__defineGetter__",
    "__defineSetter__",
    "hasOwnProperty",
    "__lookupGetter__",
    "__lookupSetter__",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toString",
    "valueOf",
    "__proto__",
    "toLocaleString",
];
const ARRAY_PROTO_KEYS: &[&str] = &[
    "length",
    "constructor",
    "at",
    "concat",
    "copyWithin",
    "fill",
    "find",
    "findIndex",
    "findLast",
    "findLastIndex",
    "lastIndexOf",
    "pop",
    "push",
    "reverse",
    "shift",
    "unshift",
    "slice",
    "sort",
    "splice",
    "includes",
    "indexOf",
    "join",
    "keys",
    "entries",
    "values",
    "forEach",
    "filter",
    "flat",
    "flatMap",
    "map",
    "every",
    "some",
    "reduce",
    "reduceRight",
    "toReversed",
    "toSorted",
    "toSpliced",
    "with",
    "toLocaleString",
    "toString",
];
const STRING_PROTO_KEYS: &[&str] = &[
    "length",
    "constructor",
    "anchor",
    "at",
    "big",
    "blink",
    "bold",
    "charAt",
    "charCodeAt",
    "codePointAt",
    "concat",
    "endsWith",
    "fontcolor",
    "fontsize",
    "fixed",
    "includes",
    "indexOf",
    "isWellFormed",
    "italics",
    "lastIndexOf",
    "link",
    "localeCompare",
    "match",
    "matchAll",
    "normalize",
    "padEnd",
    "padStart",
    "repeat",
    "replace",
    "replaceAll",
    "search",
    "slice",
    "small",
    "split",
    "strike",
    "sub",
    "substr",
    "substring",
    "sup",
    "startsWith",
    "toString",
    "toWellFormed",
    "trim",
    "trimStart",
    "trimLeft",
    "trimEnd",
    "trimRight",
    "toLocaleLowerCase",
    "toLocaleUpperCase",
    "toLowerCase",
    "toUpperCase",
    "valueOf",
];
const DATE_PROTO_KEYS: &[&str] = &[
    "constructor",
    "toString",
    "toDateString",
    "toTimeString",
    "toISOString",
    "toUTCString",
    "toGMTString",
    "getDate",
    "setDate",
    "getDay",
    "getFullYear",
    "setFullYear",
    "getHours",
    "setHours",
    "getMilliseconds",
    "setMilliseconds",
    "getMinutes",
    "setMinutes",
    "getMonth",
    "setMonth",
    "getSeconds",
    "setSeconds",
    "getTime",
    "setTime",
    "getTimezoneOffset",
    "getUTCDate",
    "setUTCDate",
    "getUTCDay",
    "getUTCFullYear",
    "setUTCFullYear",
    "getUTCHours",
    "setUTCHours",
    "getUTCMilliseconds",
    "setUTCMilliseconds",
    "getUTCMinutes",
    "setUTCMinutes",
    "getUTCMonth",
    "setUTCMonth",
    "getUTCSeconds",
    "setUTCSeconds",
    "valueOf",
    "getYear",
    "setYear",
    "toJSON",
    "toLocaleString",
    "toLocaleDateString",
    "toLocaleTimeString",
];
const SET_PROTO_KEYS: &[&str] = &[
    "constructor",
    "has",
    "add",
    "delete",
    "difference",
    "clear",
    "entries",
    "forEach",
    "intersection",
    "isSubsetOf",
    "isSupersetOf",
    "isDisjointFrom",
    "size",
    "symmetricDifference",
    "union",
    "values",
    "keys",
];
const ITERATOR_PROTO_KEYS: &[&str] = &[
    "constructor",
    "reduce",
    "toArray",
    "forEach",
    "some",
    "every",
    "find",
    "map",
    "filter",
    "take",
    "drop",
    "flatMap",
];

/// Own properties of builtin objects. `Decline` for names the engine has
/// but the evaluator does not implement; `NotOwn` for absent names.
pub(crate) fn intrinsic_own<'a>(i: Intrinsic, key: &str) -> Lookup<'a> {
    use Native as N;
    match i {
        Intrinsic::Math => match key {
            "abs" => f(N::MathAbs),
            "ceil" => f(N::MathCeil),
            "floor" => f(N::MathFloor),
            "round" => f(N::MathRound),
            "trunc" => f(N::MathTrunc),
            "sign" => f(N::MathSign),
            "sqrt" => f(N::MathSqrt),
            "max" => f(N::MathMax),
            "min" => f(N::MathMin),
            "pow" => f(N::MathPow),
            "hypot" => f(N::MathHypot),
            "fround" => f(N::MathFround),
            "clz32" => f(N::MathClz32),
            "imul" => f(N::MathImul),
            "E" => num(std::f64::consts::E),
            "LN10" => num(std::f64::consts::LN_10),
            "LN2" => num(std::f64::consts::LN_2),
            "LOG10E" => num(std::f64::consts::LOG10_E),
            "LOG2E" => num(std::f64::consts::LOG2_E),
            "PI" => num(std::f64::consts::PI),
            "SQRT1_2" => num(std::f64::consts::FRAC_1_SQRT_2),
            "SQRT2" => num(std::f64::consts::SQRT_2),
            k if MATH_KEYS.contains(&k) => Lookup::Decline,
            _ => Lookup::NotOwn,
        },
        Intrinsic::Json => match key {
            "parse" => f(N::JsonParse),
            "stringify" => f(N::JsonStringify),
            "rawJSON" | "isRawJSON" => Lookup::Decline,
            _ => Lookup::NotOwn,
        },
        Intrinsic::ObjectPrototype => match key {
            "constructor" => f(N::ObjectCtor),
            "hasOwnProperty" => f(N::ObjProtoHasOwnProperty),
            "isPrototypeOf" => f(N::ObjProtoIsPrototypeOf),
            "propertyIsEnumerable" => f(N::ObjProtoPropertyIsEnumerable),
            "toString" => f(N::ObjProtoToString),
            "valueOf" => f(N::ObjProtoValueOf),
            k if OBJECT_PROTO_KEYS.contains(&k) => Lookup::Decline,
            _ => Lookup::NotOwn,
        },
        Intrinsic::ArrayPrototype => match key {
            "constructor" => f(N::ArrayCtor),
            "length" => num(0.0),
            "at" => f(N::ArrayAt),
            "concat" => f(N::ArrayConcat),
            "entries" => f(N::ArrayEntries),
            "every" => f(N::ArrayEvery),
            "fill" => f(N::ArrayFill),
            "filter" => f(N::ArrayFilter),
            "find" => f(N::ArrayFind),
            "findIndex" => f(N::ArrayFindIndex),
            "findLast" => f(N::ArrayFindLast),
            "findLastIndex" => f(N::ArrayFindLastIndex),
            "flat" => f(N::ArrayFlat),
            "flatMap" => f(N::ArrayFlatMap),
            "forEach" => f(N::ArrayForEach),
            "includes" => f(N::ArrayIncludes),
            "indexOf" => f(N::ArrayIndexOf),
            "join" => f(N::ArrayJoin),
            "keys" => f(N::ArrayKeys),
            "lastIndexOf" => f(N::ArrayLastIndexOf),
            "map" => f(N::ArrayMap),
            "pop" => f(N::ArrayPop),
            "push" => f(N::ArrayPush),
            "reduce" => f(N::ArrayReduce),
            "reduceRight" => f(N::ArrayReduceRight),
            "reverse" => f(N::ArrayReverse),
            "shift" => f(N::ArrayShift),
            "slice" => f(N::ArraySlice),
            "some" => f(N::ArraySome),
            "sort" => f(N::ArraySort),
            "splice" => f(N::ArraySplice),
            "toReversed" => f(N::ArrayToReversed),
            "toSorted" => f(N::ArrayToSorted),
            "toSpliced" => f(N::ArrayToSpliced),
            "toString" => f(N::ArrayToString),
            "unshift" => f(N::ArrayUnshift),
            "values" => f(N::ArrayValues),
            "with" => f(N::ArrayWith),
            k if ARRAY_PROTO_KEYS.contains(&k) => Lookup::Decline,
            _ => Lookup::NotOwn,
        },
        Intrinsic::StringPrototype => match key {
            "constructor" => f(N::StringCtor),
            "length" => num(0.0),
            "at" => f(N::StrAt),
            "charAt" => f(N::StrCharAt),
            "charCodeAt" => f(N::StrCharCodeAt),
            "codePointAt" => f(N::StrCodePointAt),
            "concat" => f(N::StrConcat),
            "endsWith" => f(N::StrEndsWith),
            "includes" => f(N::StrIncludes),
            "indexOf" => f(N::StrIndexOf),
            "isWellFormed" => f(N::StrIsWellFormed),
            "lastIndexOf" => f(N::StrLastIndexOf),
            "match" => f(N::StrMatch),
            "matchAll" => f(N::StrMatchAll),
            "normalize" => f(N::StrNormalize),
            "padEnd" => f(N::StrPadEnd),
            "padStart" => f(N::StrPadStart),
            "repeat" => f(N::StrRepeat),
            "replace" => f(N::StrReplace),
            "replaceAll" => f(N::StrReplaceAll),
            "search" => f(N::StrSearch),
            "slice" => f(N::StrSlice),
            "split" => f(N::StrSplit),
            "startsWith" => f(N::StrStartsWith),
            "substr" => f(N::StrSubstr),
            "substring" => f(N::StrSubstring),
            "toLowerCase" => f(N::StrToLowerCase),
            "toString" => f(N::StrToString),
            "toUpperCase" => f(N::StrToUpperCase),
            "toWellFormed" => f(N::StrToWellFormed),
            "trim" => f(N::StrTrim),
            "trimEnd" | "trimRight" => f(N::StrTrimEnd),
            "trimStart" | "trimLeft" => f(N::StrTrimStart),
            "valueOf" => f(N::StrValueOf),
            k if STRING_PROTO_KEYS.contains(&k) => Lookup::Decline,
            _ => Lookup::NotOwn,
        },
        Intrinsic::NumberPrototype => match key {
            "constructor" => f(N::NumberCtor),
            "toString" => f(N::NumToString),
            "toFixed" => f(N::NumToFixed),
            "toExponential" => f(N::NumToExponential),
            "toPrecision" => f(N::NumToPrecision),
            "valueOf" => f(N::NumValueOf),
            "toLocaleString" => f(N::NumToLocaleString),
            _ => Lookup::NotOwn,
        },
        Intrinsic::BooleanPrototype => match key {
            "constructor" => f(N::BooleanCtor),
            "toString" => f(N::BooleanProtoToString),
            "valueOf" => f(N::BooleanProtoValueOf),
            _ => Lookup::NotOwn,
        },
        Intrinsic::BigIntPrototype => match key {
            "constructor" => f(N::BigIntCtor),
            "toString" => f(N::BigIntProtoToString),
            "valueOf" => f(N::BigIntProtoValueOf),
            "toLocaleString" => Lookup::Decline,
            _ => Lookup::NotOwn,
        },
        Intrinsic::FunctionPrototype => match key {
            "call" => f(N::FuncCall),
            "apply" => f(N::FuncApply),
            "bind" => f(N::FuncBind),
            "length" | "name" | "arguments" | "caller" | "constructor" | "toString" => {
                Lookup::Decline
            }
            _ => Lookup::NotOwn,
        },
        Intrinsic::DatePrototype => match key {
            "constructor" => f(N::DateCtor),
            "getTime" => f(N::DateGetTime),
            "valueOf" => f(N::DateValueOf),
            "getFullYear" => f(N::DateGetFullYear),
            "getMonth" => f(N::DateGetMonth),
            "getDate" => f(N::DateGetDate),
            "getDay" => f(N::DateGetDay),
            "getHours" => f(N::DateGetHours),
            "getMinutes" => f(N::DateGetMinutes),
            "getSeconds" => f(N::DateGetSeconds),
            "getMilliseconds" => f(N::DateGetMilliseconds),
            "getUTCFullYear" => f(N::DateGetUtcFullYear),
            "getUTCMonth" => f(N::DateGetUtcMonth),
            "getUTCDate" => f(N::DateGetUtcDate),
            "getUTCDay" => f(N::DateGetUtcDay),
            "getUTCHours" => f(N::DateGetUtcHours),
            "getUTCMinutes" => f(N::DateGetUtcMinutes),
            "getUTCSeconds" => f(N::DateGetUtcSeconds),
            "getUTCMilliseconds" => f(N::DateGetUtcMilliseconds),
            "getTimezoneOffset" => f(N::DateGetTimezoneOffset),
            "setTime" => f(N::DateSetTime),
            "setFullYear" => f(N::DateSetFullYear),
            "setMonth" => f(N::DateSetMonth),
            "setDate" => f(N::DateSetDate),
            "setHours" => f(N::DateSetHours),
            "setMinutes" => f(N::DateSetMinutes),
            "setSeconds" => f(N::DateSetSeconds),
            "setMilliseconds" => f(N::DateSetMilliseconds),
            "setUTCFullYear" => f(N::DateSetUtcFullYear),
            "setUTCMonth" => f(N::DateSetUtcMonth),
            "setUTCDate" => f(N::DateSetUtcDate),
            "setUTCHours" => f(N::DateSetUtcHours),
            "setUTCMinutes" => f(N::DateSetUtcMinutes),
            "setUTCSeconds" => f(N::DateSetUtcSeconds),
            "setUTCMilliseconds" => f(N::DateSetUtcMilliseconds),
            "toISOString" => f(N::DateToIsoString),
            "toJSON" => f(N::DateToJson),
            "toString" => f(N::DateToString),
            "toDateString" => f(N::DateToDateString),
            "toTimeString" => f(N::DateToTimeString),
            "toUTCString" | "toGMTString" => f(N::DateToUtcString),
            k if DATE_PROTO_KEYS.contains(&k) => Lookup::Decline,
            _ => Lookup::NotOwn,
        },
        Intrinsic::MapPrototype => match key {
            "constructor" => f(N::MapCtor),
            "get" => f(N::MapGet),
            "set" => f(N::MapSet),
            "has" => f(N::MapHas),
            "delete" => f(N::MapDelete),
            "clear" => f(N::MapClear),
            "forEach" => f(N::MapForEach),
            "keys" => f(N::MapKeys),
            "values" => f(N::MapValues),
            "entries" => f(N::MapEntries),
            "size" => Lookup::Getter(N::MapSize),
            _ => Lookup::NotOwn,
        },
        Intrinsic::SetPrototype => match key {
            "constructor" => f(N::SetCtor),
            "add" => f(N::SetAdd),
            "has" => f(N::SetHas),
            "delete" => f(N::SetDelete),
            "clear" => f(N::SetClear),
            "forEach" => f(N::SetForEach),
            "values" | "keys" => f(N::SetValues),
            "entries" => f(N::SetEntries),
            "size" => Lookup::Getter(N::SetSize),
            k if SET_PROTO_KEYS.contains(&k) => Lookup::Decline,
            _ => Lookup::NotOwn,
        },
        Intrinsic::RegExpPrototype => match key {
            "constructor" => f(N::RegExpCtor),
            "exec" => f(N::RegExpExec),
            "test" => f(N::RegExpTest),
            "toString" => f(N::RegExpToString),
            "source" => Lookup::Getter(N::RegExpSource),
            "flags" => Lookup::Getter(N::RegExpFlags),
            "global" => Lookup::Getter(N::RegExpGlobal),
            "ignoreCase" => Lookup::Getter(N::RegExpIgnoreCase),
            "multiline" => Lookup::Getter(N::RegExpMultiline),
            "dotAll" => Lookup::Getter(N::RegExpDotAll),
            "unicode" => Lookup::Getter(N::RegExpUnicode),
            "unicodeSets" => Lookup::Getter(N::RegExpUnicodeSets),
            "sticky" => Lookup::Getter(N::RegExpSticky),
            "hasIndices" => Lookup::Getter(N::RegExpHasIndices),
            "compile" => Lookup::Decline,
            _ => Lookup::NotOwn,
        },
        Intrinsic::Intl => match key {
            "NumberFormat" => f(N::NumberFormatCtor),
            _ => Lookup::Decline,
        },
        Intrinsic::NumberFormatPrototype => match key {
            "constructor" => f(N::NumberFormatCtor),
            "format" => Lookup::Getter(N::NumberFormatGet),
            _ => Lookup::Decline,
        },
        Intrinsic::ErrorPrototype(kind) => match key {
            "constructor" => f(error_ctor(kind)),
            "name" => Lookup::Value(Value::str(kind.name())),
            "message" => Lookup::Value(Value::str("")),
            "toString" if kind == ErrorKind::Error => f(N::ErrorProtoToString),
            _ => Lookup::NotOwn,
        },
        Intrinsic::IteratorPrototype => match key {
            "toArray" => f(N::IterToArray),
            "forEach" => f(N::IterForEach),
            "reduce" => f(N::IterReduce),
            "some" => f(N::IterSome),
            "every" => f(N::IterEvery),
            "find" => f(N::IterFind),
            k if ITERATOR_PROTO_KEYS.contains(&k) => Lookup::Decline,
            _ => Lookup::NotOwn,
        },
        Intrinsic::ArrayIteratorPrototype
        | Intrinsic::MapIteratorPrototype
        | Intrinsic::SetIteratorPrototype
        | Intrinsic::StringIteratorPrototype
        | Intrinsic::RegExpStringIteratorPrototype => match key {
            "next" => f(N::IterNext),
            _ => Lookup::NotOwn,
        },
    }
}

/// The prototype of a builtin object.
pub(crate) fn intrinsic_proto<'a>(i: Intrinsic) -> Value<'a> {
    match i {
        Intrinsic::ObjectPrototype => Value::Null,
        Intrinsic::ErrorPrototype(k) if k != ErrorKind::Error => {
            Value::Intrinsic(Intrinsic::ErrorPrototype(ErrorKind::Error))
        }
        Intrinsic::ArrayIteratorPrototype
        | Intrinsic::MapIteratorPrototype
        | Intrinsic::SetIteratorPrototype
        | Intrinsic::StringIteratorPrototype
        | Intrinsic::RegExpStringIteratorPrototype => {
            Value::Intrinsic(Intrinsic::IteratorPrototype)
        }
        _ => Value::Intrinsic(Intrinsic::ObjectPrototype),
    }
}

/// Globals of the browser that a server render (Node) does not have: code
/// evaluated at build time runs where React's server renderer runs, so
/// reading one throws a ReferenceError and `typeof` gives "undefined".
pub(crate) fn browser_only_global(name: &str) -> bool {
    matches!(
        name,
        "window"
            | "document"
            | "localStorage"
            | "sessionStorage"
            | "location"
            | "HTMLElement"
            | "Element"
            | "customElements"
            | "requestAnimationFrame"
            | "cancelAnimationFrame"
            | "getComputedStyle"
            | "matchMedia"
            | "IntersectionObserver"
            | "ResizeObserver"
            | "MutationObserver"
    )
}

/// Global bindings by name, for identifiers that resolve to no symbol.
pub(crate) fn global<'a>(name: &str) -> Option<Value<'a>> {
    use Native as N;
    Some(match name {
        "undefined" => Value::Undefined,
        "NaN" => Value::Number(f64::NAN),
        "Infinity" => Value::Number(f64::INFINITY),
        "Math" => Value::Intrinsic(Intrinsic::Math),
        "JSON" => Value::Intrinsic(Intrinsic::Json),
        "Intl" => Value::Intrinsic(Intrinsic::Intl),
        "Object" => Value::Native(N::ObjectCtor),
        "Array" => Value::Native(N::ArrayCtor),
        "String" => Value::Native(N::StringCtor),
        "Number" => Value::Native(N::NumberCtor),
        "Boolean" => Value::Native(N::BooleanCtor),
        "BigInt" => Value::Native(N::BigIntCtor),
        "Date" => Value::Native(N::DateCtor),
        "Map" => Value::Native(N::MapCtor),
        "Set" => Value::Native(N::SetCtor),
        "RegExp" => Value::Native(N::RegExpCtor),
        "Error" => Value::Native(N::ErrorCtor),
        "TypeError" => Value::Native(N::TypeErrorCtor),
        "RangeError" => Value::Native(N::RangeErrorCtor),
        "SyntaxError" => Value::Native(N::SyntaxErrorCtor),
        "ReferenceError" => Value::Native(N::ReferenceErrorCtor),
        "EvalError" => Value::Native(N::EvalErrorCtor),
        "URIError" => Value::Native(N::UriErrorCtor),
        "parseInt" => Value::Native(N::ParseInt),
        "parseFloat" => Value::Native(N::ParseFloat),
        "isNaN" => Value::Native(N::IsNaN),
        "isFinite" => Value::Native(N::IsFinite),
        "encodeURIComponent" => Value::Native(N::EncodeUriComponent),
        "encodeURI" => Value::Native(N::EncodeUri),
        "decodeURIComponent" => Value::Native(N::DecodeUriComponent),
        "decodeURI" => Value::Native(N::DecodeUri),
        _ => return None,
    })
}

/// Calls a builtin.
pub(crate) fn call<'a>(
    ev: &mut Evaluator<'a, '_>,
    n: Native,
    this: &Value<'a>,
    args: &[Value<'a>],
) -> R<'a> {
    ev.tick(1)?;
    let examines = match n.category() {
        Category::Global => n != Native::StringCtor,
        Category::Array => matches!(
            n,
            Native::ArrayIncludes | Native::ArrayIndexOf | Native::ArrayLastIndexOf
        ),
        Category::String => n != Native::StrConcat,
        Category::Number
        | Category::Date
        | Category::Collection
        | Category::RegExp
        | Category::Intl => true,
        _ => false,
    };
    if examines {
        args.iter().for_each(|a| ev.examine(a));
    }
    match n.category() {
        Category::Global => global::call(ev, n, this, args),
        Category::Object => object::call(ev, n, this, args),
        Category::Array => array::call(ev, n, this, args),
        Category::String => string::call(ev, n, this, args),
        Category::Number => math::call_number(ev, n, this, args),
        Category::Math => math::call(ev, n, args),
        Category::Json => json::call(ev, n, args),
        Category::Date => date::call(ev, n, this, args),
        Category::Collection => collections::call(ev, n, this, args),
        Category::RegExp => regexp::call(ev, n, this, args),
        Category::Function => object::call_function_proto(ev, n, this, args),
        Category::Iterator => array::call_iterator(ev, n, this, args),
        Category::Intl => intl::call(ev, n, this, args),
    }
}

/// `new` on a builtin.
pub(crate) fn construct<'a>(ev: &mut Evaluator<'a, '_>, n: Native, args: &[Value<'a>]) -> R<'a> {
    ev.tick(1)?;
    match n {
        Native::DateCtor => date::construct(ev, args),
        Native::MapCtor | Native::SetCtor => collections::construct(ev, n, args),
        Native::RegExpCtor => regexp::construct(ev, args),
        Native::NumberFormatCtor => call(ev, n, &Value::Undefined, args),
        Native::ArrayCtor | Native::ObjectCtor => call(ev, n, &Value::Undefined, args),
        n if n.error_kind().is_some() => global::construct_error(ev, n, args),
        // Primitive wrapper objects are not modelled.
        _ => Err(ev.decline("wrapper object")),
    }
}

/// An argument or undefined.
pub(crate) fn arg<'a>(args: &[Value<'a>], i: usize) -> Value<'a> {
    args.get(i).cloned().unwrap_or(Value::Undefined)
}

pub(crate) fn key<'a>(s: &'static str) -> JsStr<'a> {
    JsStr::Borrowed(s)
}
