//! What the parts of the platform that are written in JavaScript stand on.
//!
//! Those parts (`krate_native_logic::web`) are the same source as the platform
//! layer of the script engine, compiled with the app when its scripts name
//! them. They find these functions at `Symbol.for('krate.native')`; a node is
//! its own object here, not a number.

use super::*;

/// Functions of the parts that the runtime calls.
#[derive(Default)]
pub(super) struct Hooks<'g> {
    /// After the animation callbacks of a frame; true when one of them ran a
    /// callback of the page.
    pub frame: RefCell<Vec<V<'g>>>,
    pub environment: RefCell<Vec<V<'g>>>,
    pub scrolled: RefCell<Vec<V<'g>>>,
    pub answer: Cell<V<'g>>,
    /// Told of each change of the tree while an observer listens.
    pub mutation: Cell<V<'g>>,
    /// Told of the events of editing, the clipboard and dragging.
    pub user: Cell<V<'g>>,
    /// The part that has popovers: their buttons, light dismiss, Escape.
    pub popover: Cell<V<'g>>,
    /// The part that has the event classes reads what `new` was given.
    pub fields: Cell<bool>,
    /// A part asked for a frame.
    pub wanted: Cell<bool>,
    /// Observers are connected: each rendered frame is one for them.
    pub observing: Cell<bool>,
    /// Prototypes of elements by name, for the parts that have classes.
    pub tags: RefCell<FastMap<String, &'g Obj<'g>>>,
}

impl<'g> Hooks<'g> {
    pub fn trace(&self, t: &mut Tracer<'g>) {
        for list in [&self.frame, &self.environment, &self.scrolled] {
            list.borrow().iter().for_each(|v| t.value(*v));
        }
        self.tags.borrow().values().for_each(|o| t.obj(o));
        t.value(self.answer.get());
        t.value(self.mutation.get());
        t.value(self.user.get());
        t.value(self.popover.get());
    }
}

fn strings<'g>(cx: Cx<'g>, all: Vec<String>) -> V<'g> {
    cx.array(all.iter().map(|s| cx.str(s)).collect())
}

fn numbers<'g>(cx: Cx<'g>, all: &[f64]) -> V<'g> {
    cx.array(all.iter().map(|n| V::Num(*n)).collect())
}

/// The numbers of an operation of the host, zeros where it has none.
fn some<'g>(cx: Cx<'g>, all: Vec<f64>, count: usize) -> V<'g> {
    let mut all = all;
    all.resize(count, 0.0);
    numbers(cx, &all)
}

pub(super) fn bytes<'g>(cx: Cx<'g>, all: &[u8]) -> V<'g> {
    cx.bytes(all.to_vec())
}

/// The bytes of a buffer or a view, and of anything else its text.
pub(super) fn bytes_of<'g>(cx: Cx<'g>, v: V<'g>) -> R<'g, Vec<u8>> {
    Ok(match cx.read_bytes(v) {
        Some(all) => all,
        None => cx.to_string(v)?.into_bytes(),
    })
}

/// What is in an array or a typed array.
fn each<'g, T>(cx: Cx<'g>, list: V<'g>, get: impl Fn(V<'g>) -> R<'g, T>) -> R<'g, Vec<T>> {
    let length = cx.get_atom(list, cx.names.length)?;
    let places = 0..cx.to_num(length)? as u32;
    places.map(|i| get(cx.index(list, V::Num(i.into()))?)).collect()
}

/// What the host found of the targets that changed, `undefined` for none.
fn places<'g>(cx: Cx<'g>, found: Vec<f64>) -> V<'g> {
    if found.is_empty() { V::Undef } else { numbers(cx, &found) }
}

/// `urlParse` of the engine's natives: href, protocol, username, password,
/// host, hostname, port, pathname, search, hash, origin.
fn url_parts<'g>(cx: Cx<'g>, parts: Vec<String>) -> V<'g> {
    let Ok(
        [
            href,
            protocol,
            host,
            hostname,
            port,
            path,
            search,
            hash,
            origin,
        ],
    ) = <[String; 9]>::try_from(parts)
    else {
        return V::Undef;
    };
    let authority = href
        .split_once("//")
        .map_or("", |a| a.1.split(['/', '?', '#']).next().unwrap_or(""));
    let (user, password) = authority
        .rsplit_once('@')
        .map_or(("", ""), |(u, _)| u.split_once(':').unwrap_or((u, "")));
    let (user, password) = (user.to_string(), password.to_string());
    let all = [
        href, protocol, user, password, host, hostname, port, path, search, hash, origin,
    ];
    strings(cx, all.to_vec())
}

fn push_hook<'g>(list: &RefCell<Vec<V<'g>>>, f: V<'g>) -> R<'g> {
    list.borrow_mut().push(f);
    Ok(V::Undef)
}

static NATIVE: &[FnInfo] = methods! {
    "attr" 2 |cx, _, args| {
        let (id, name) = (id_of(cx, arg(args, 0))?, cx.to_string(arg(args, 1))?);
        Ok(host(cx).attribute(id, &name).map_or(V::Undef, |v| cx.str(&v)))
    };
    "setAttr" 3 |cx, _, args| {
        let (id, name) = (id_of(cx, arg(args, 0))?, cx.to_string(arg(args, 1))?);
        let value = cx.to_string(arg(args, 2))?;
        put_attribute(cx, id, &name, Some(&value));
        Ok(V::Undef)
    };
    "delAttr" 2 |cx, _, args| {
        let (id, name) = (id_of(cx, arg(args, 0))?, cx.to_string(arg(args, 1))?);
        put_attribute(cx, id, &name, None);
        Ok(V::Undef)
    };
    "value" 1 |cx, _, args| {
        let id = id_of(cx, arg(args, 0))?;
        Ok(host(cx).value(id).map_or(V::Undef, |v| cx.str(&v)))
    };
    "showPicker" 1 |cx, _, args| {
        let id = id_of(cx, arg(args, 0))?;
        host(cx).show_picker(id);
        Ok(V::Undef)
    };
    "setValue" 2 |cx, _, args| {
        let (id, value) = (id_of(cx, arg(args, 0))?, cx.to_string(arg(args, 1))?);
        super::element::set_value(cx, id, &value);
        Ok(V::Undef)
    };
    "checked" 1 |cx, _, args| {
        let id = id_of(cx, arg(args, 0))?;
        Ok(host(cx).checked(id).map_or(V::Undef, |on| V::Num(on.into())))
    };
    "setChecked" 2 |cx, _, args| {
        let id = id_of(cx, arg(args, 0))?;
        host(cx).set_checked(id, arg(args, 1).truthy());
        Ok(V::Undef)
    };
    "setIndeterminate" 2 |cx, _, args| {
        let id = id_of(cx, arg(args, 0))?;
        host(cx).set_indeterminate(id, arg(args, 1).truthy());
        Ok(V::Undef)
    };
    "selected" 1 |cx, _, args| {
        let id = id_of(cx, arg(args, 0))?;
        Ok(host(cx).option_selected(id).map_or(V::Undef, |on| V::Num(on.into())))
    };
    "setSelected" 2 |cx, _, args| {
        let id = id_of(cx, arg(args, 0))?;
        host(cx).set_option_selected(id, arg(args, 1).truthy());
        Ok(V::Undef)
    };
    "setSel" 4 |cx, _, args| {
        let mut all = [0.0; 4];
        all[0] = id_of(cx, arg(args, 0))?.0 as f64;
        all[1] = cx.to_num(arg(args, 1))?;
        all[2] = cx.to_num(arg(args, 2))?;
        all[3] = f64::from(u8::from(arg(args, 3).truthy()));
        let answer = host(cx).editing("setSel", &all, &[]);
        Ok(V::Bool(krate_logic_abi::unpack(&answer).0.first() == Some(&1.0)))
    };
    "fieldSel" 1 |cx, _, args| {
        let id = id_of(cx, arg(args, 0))?.0 as f64;
        let answer = host(cx).editing("fieldSel", &[id], &[]);
        Ok(numbers(cx, &krate_logic_abi::unpack(&answer).0))
    };
    "sanitize" 3 |cx, _, args| {
        let id = id_of(cx, arg(args, 0))?;
        let (kind, text) = (cx.to_string(arg(args, 1))?, cx.to_string(arg(args, 2))?);
        Ok(cx.str(&host(cx).sanitize_value(id, &kind, &text)))
    };
    "stepped" 3 |cx, _, args| {
        let id = id_of(cx, arg(args, 0))?;
        let (text, by) = (cx.to_string(arg(args, 1))?, cx.to_num(arg(args, 2))?);
        Ok(str_or_null(cx, host(cx).stepped_value(id, &text, by)))
    };
    "numberValidity" 3 |cx, _, args| {
        let id = id_of(cx, arg(args, 0))?;
        let (kind, text) = (cx.to_string(arg(args, 1))?, cx.to_string(arg(args, 2))?);
        let all = host(cx).value_faults(id, &kind, &text);
        Ok(cx.array(all.iter().map(|f| V::Bool(*f != 0.0)).collect()))
    };
    "dateNumber" 2 |cx, _, args| {
        let (kind, text) = (cx.to_string(arg(args, 0))?, cx.to_string(arg(args, 1))?);
        Ok(V::Num(host(cx).date_number(&kind, &text)))
    };
    "dateText" 2 |cx, _, args| {
        let (kind, number) = (cx.to_string(arg(args, 0))?, cx.to_num(arg(args, 1))?);
        Ok(cx.str(&host(cx).date_text(&kind, number)))
    };
    "selectAll" 1 |cx, _, args| {
        let id = id_of(cx, arg(args, 0))?;
        let end = host(cx).value(id).map_or(0, |v| v.encode_utf16().count() as u32);
        host(cx).set_selection(id, 0, end);
        Ok(V::Undef)
    };
    "navigate" 1 |cx, _, args| {
        let url = cx.to_string(arg(args, 0))?;
        host(cx).navigate(&url, false);
        Ok(V::Undef)
    };
    "offsets" 1 |cx, _, args| {
        let id = id_of(cx, arg(args, 0))?;
        Ok(some(cx, host(cx).offsets(id), 4))
    };
    "imageInfo" 1 |cx, _, args| {
        let url = cx.to_string(arg(args, 0))?;
        let size = host(cx).image_size(&url);
        Ok(if size.is_empty() { V::Undef } else { numbers(cx, &size) })
    };
    // Text is what the host's clipboard holds.
    "clipMayWrite" 0 |_cx, _, _| Ok(V::Bool(true));
    "clipWrite" 1 |cx, _, args| {
        host(cx).set_clipboard(&cx.to_string(arg(args, 0))?);
        Ok(V::Undef)
    };
    "clipRead" 0 |cx, _, _| Ok(host(cx).clipboard().map_or(V::Undef, |t| cx.str(&t)));
    // The other formats, as the operations on transfers have them.
    "clipFormats" 0 |cx, _, _| {
        let answer = host(cx).editing("clipFormats", &[], &krate_logic_abi::pack(&[], &[]));
        let (status, names) = krate_logic_abi::unpack(&answer);
        if status == [0.0] {
            return Ok(V::Undef);
        }
        let names = names.iter().map(|n| String::from_utf8_lossy(n).into_owned());
        Ok(strings(cx, names.collect()))
    };
    "clipReadFormat" 1 |cx, _, args| {
        let name = cx.to_string(arg(args, 0))?;
        let asked = krate_logic_abi::pack(&[], &[name.as_bytes()]);
        let answer = host(cx).editing("clipReadFormat", &[], &asked);
        let found = krate_logic_abi::unpack(&answer).1;
        Ok(found.first().map_or(V::Undef, |b| bytes(cx, b)))
    };
    "clipWriteFormats" 2 |cx, _, args| {
        let mut all = Vec::new();
        for name in cx.array_like(arg(args, 0))? {
            all.push(cx.to_string(name)?.into_bytes());
        }
        for data in cx.array_like(arg(args, 1))? {
            all.push(bytes_of(cx, data)?);
        }
        let all: Vec<&[u8]> = all.iter().map(Vec::as_slice).collect();
        host(cx).editing("clipWriteFormats", &[], &krate_logic_abi::pack(&[], &all));
        Ok(V::Undef)
    };
    "report" 1 |cx, _, args| {
        cx.exc.set(arg(args, 0));
        cx.report();
        Ok(V::Undef)
    };
    "onFrame" 1 |cx, _, args| push_hook(&dom(cx).hooks.frame, arg(args, 0));
    "onEnvironment" 1 |cx, _, args| push_hook(&dom(cx).hooks.environment, arg(args, 0));
    "onScrolled" 1 |cx, _, args| push_hook(&dom(cx).hooks.scrolled, arg(args, 0));
    "onAnswer" 1 |cx, _, args| {
        dom(cx).hooks.answer.set(arg(args, 0));
        Ok(V::Undef)
    };
    "onMutation" 1 |cx, _, args| {
        dom(cx).hooks.mutation.set(arg(args, 0));
        Ok(V::Undef)
    };
    // Compiled pages cannot do it. A fault moves the page to the script engine.
    "refuse" 1 |cx, _, args| {
        let what = cx.to_string(arg(args, 0))?;
        panic!("the page called `{what}`, which only the script engine has")
    };
    "queueTask" 1 |cx, _, args| {
        dom(cx).tasks.borrow_mut().push_back((arg(args, 0), V::Undef, Vec::new()));
        host(cx).wake(0.0);
        Ok(V::Undef)
    };
    "requestFrame" 0 |cx, _, _| {
        dom(cx).hooks.wanted.set(true);
        host(cx).request_frame();
        Ok(V::Undef)
    };
    "rendered" 1 |cx, _, args| {
        let id = id_of(cx, arg(args, 0))?;
        Ok(V::Num(host(cx).rendered(id).into()))
    };
    "observing" 1 |cx, _, args| {
        dom(cx).hooks.observing.set(arg(args, 0).truthy());
        Ok(V::Undef)
    };
    "define" 2 |cx, _, args| {
        let name = cx.to_string(arg(args, 0))?;
        if let V::Obj(proto) = cx.get_atom(arg(args, 1), cx.names.prototype)? {
            dom(cx).hooks.tags.borrow_mut().insert(name, proto);
        }
        Ok(V::Undef)
    };
    "drain" 0 |cx, _, _| { cx.run_jobs(); Ok(V::Undef) };
    "now" 0 |cx, _, _| Ok(V::Num(dom(cx).time()));
    "vp" 0 |cx, _, _| Ok(some(cx, host(cx).viewport(), 6));
    "pointer" 0 |cx, _, _| {
        let code = host(cx).viewport().get(7).copied();
        Ok(V::Num(code.unwrap_or(0.0)))
    };
    "preferences" 0 |cx, _, _| {
        let bits = host(cx).viewport().get(6).copied();
        Ok(V::Num(bits.unwrap_or(0.0)))
    };
    "scheme" 0 |cx, _, _| {
        let dark = host(cx).viewport().get(5).is_some_and(|d| *d != 0.0);
        Ok(cx.str(if dark { "dark" } else { "light" }))
    };
    "boxes" 1 |cx, _, args| {
        let id = id_of(cx, arg(args, 0))?;
        Ok(some(cx, host(cx).boxes(id), 6))
    };
    "svgTextMetrics" 1 |cx, _, args| {
        let id = id_of(cx, arg(args, 0))?;
        Ok(some(cx, host(cx).svg_text_metrics(id), 5))
    };
    "rect" 1 |cx, _, args| {
        let id = id_of(cx, arg(args, 0))?;
        Ok(some(cx, host(cx).rect(id), 4))
    };
    // The targets of an observer as the next two take them: a list of nodes.
    "targets" 1 |_cx, _, args| Ok(arg(args, 0));
    "resized" 2 |cx, _, args| {
        let targets = each(cx, arg(args, 0), |v| id_of(cx, v))?;
        let known = each(cx, arg(args, 1), |v| cx.to_num(v))?;
        Ok(places(cx, host(cx).resized(&targets, &known)))
    };
    "crossed" 5 |cx, _, args| {
        let targets = each(cx, arg(args, 0), |v| id_of(cx, v))?;
        let num = |v| cx.to_num(v);
        let known = each(cx, arg(args, 1), num)?;
        let within = match arg(args, 2) {
            V::Undef => None,
            node => Some(id_of(cx, node)?),
        };
        let (root, thresholds) = (each(cx, arg(args, 3), num)?, each(cx, arg(args, 4), num)?);
        let found = host(cx).crossed(&targets, &known, within, &root, &thresholds);
        Ok(places(cx, found))
    };
    "parse" 2 |cx, _, args| {
        let context = id_of(cx, arg(args, 0)).ok();
        cx.caught();
        let html = cx.to_string(arg(args, 1))?;
        let id = host(cx).parse_fragment(context, &html);
        Ok(new_node(cx, id))
    };
    "parseDoc" 1 |cx, _, args| {
        let html = cx.to_string(arg(args, 0))?;
        let id = host(cx).parse_document(&html);
        Ok(new_node(cx, id))
    };
    "storeAll" 1 |cx, _, args| {
        let kind = cx.to_num(arg(args, 0))? as u32;
        Ok(strings(cx, host(cx).storage(kind)))
    };
    "storeSet" 3 |cx, _, args| {
        let kind = cx.to_num(arg(args, 0))? as u32;
        let key = cx.to_string(arg(args, 1))?;
        let value = match arg(args, 2) {
            V::Undef => None,
            v => Some(cx.to_string(v)?),
        };
        host(cx).store(kind, Some(&key), value.as_deref());
        Ok(V::Undef)
    };
    "urlParse" 2 |cx, _, args| {
        let input = cx.to_string(arg(args, 0))?;
        let base = match arg(args, 1) {
            V::Undef => None,
            v => Some(cx.to_string(v)?),
        };
        Ok(url_parts(cx, host(cx).parse_url(&input, base.as_deref())))
    };
    "urlSet" 3 |cx, _, args| {
        let href = cx.to_string(arg(args, 0))?;
        let part = cx.to_num(arg(args, 1))? as u32;
        let value = cx.to_string(arg(args, 2))?;
        // The host has no user name and password among its parts.
        let part = match part {
            1 => 1,
            4..=9 => part - 2,
            _ => return Ok(V::Undef),
        };
        Ok(url_parts(cx, host(cx).set_url_part(&href, part, &value)))
    };
    "utf8Encode" 1 |cx, _, args| Ok(bytes(cx, cx.to_string(arg(args, 0))?.as_bytes()));
    "utf8Decode" 2 |cx, _, args| {
        let all = bytes_of(cx, arg(args, 0))?;
        let stream = arg(args, 1).truthy();
        let (mut text, mut used, mut valid) = (String::new(), all.len(), true);
        for chunk in all.utf8_chunks() {
            text.push_str(chunk.valid());
            let broken = chunk.invalid();
            let cut = std::str::from_utf8(broken)
                .is_err_and(|e| e.valid_up_to() == 0 && e.error_len().is_none());
            if stream && cut {
                used -= broken.len();
            } else if !broken.is_empty() {
                text.push(char::REPLACEMENT_CHARACTER);
                valid = false;
            }
        }
        Ok(cx.array(vec![cx.str(&text), V::Num(used as f64), V::Bool(valid)]))
    };
    "fetch" 5 |cx, _, args| {
        let id = cx.to_num(arg(args, 0))? as u32;
        let (method, url) = (cx.to_string(arg(args, 1))?, cx.to_string(arg(args, 2))?);
        let mut headers = String::new();
        for (i, v) in cx.array_like(arg(args, 3))?.into_iter().enumerate() {
            headers.push_str(&cx.to_string(v)?);
            headers.push(if i % 2 == 0 { '\n' } else { '\n' });
        }
        let body = match arg(args, 4) {
            V::Undef | V::Null => None,
            v => Some(bytes_of(cx, v)?),
        };
        host(cx).fetch(id, &method, &url, &headers, body.as_deref());
        Ok(V::Undef)
    };
    "fetchAbort" 1 |cx, _, args| {
        host(cx).fetch_abort(cx.to_num(arg(args, 0))? as u32);
        Ok(V::Undef)
    };
    "dispatchTrusted" 2 |cx, _, args| {
        let ev = super::events::trust(cx, arg(args, 1))?;
        super::events::dispatch(cx, arg(args, 0), ev).map(V::Bool)
    };
    "eventFields" 0 |cx, _, _| {
        dom(cx).hooks.fields.set(true);
        Ok(V::Undef)
    };
    "initEvent" 4 |cx, _, args| {
        let e = event_of(cx, arg(args, 0))?;
        if e.phase.get() == 0 {
            e.kind.set(cx.to_key(arg(args, 1))?);
            e.bubbles.set(arg(args, 2).truthy());
            e.cancelable.set(arg(args, 3).truthy());
        }
        Ok(V::Undef)
    };
    "attrs" 1 |cx, _, args| {
        let id = id_of(cx, arg(args, 0))?;
        Ok(strings(cx, host(cx).attributes(id)))
    };
    "cookieGet" 0 |cx, _, _| Ok(cx.str(&host(cx).cookies()));
    "cookieSet" 1 |cx, _, args| {
        let text = cx.to_string(arg(args, 0))?;
        host(cx).set_cookie(&text);
        Ok(V::Undef)
    };
    "byId" 1 |cx, _, args| {
        let name = cx.to_string(arg(args, 0))?;
        Ok(maybe(cx, host(cx).element_by_id(&name)))
    };
    "fromPoint" 2 |cx, _, args| {
        let (x, y) = (cx.to_num(arg(args, 0))?, cx.to_num(arg(args, 1))?);
        flush(cx);
        Ok(maybe(cx, host(cx).element_at(x, y)))
    };
    "dialog" 3 |cx, _, args| {
        let kind = cx.to_num(arg(args, 0))? as u32;
        let (message, default) = (cx.to_string(arg(args, 1))?, cx.to_string(arg(args, 2))?);
        Ok(str_or_null(cx, host(cx).dialog(kind, &message, &default)))
    };
    "close" 0 |cx, _, _| { host(cx).close(); Ok(V::Undef) };
    "scrollTo" 2 |cx, _, args| {
        let (x, y) = (cx.to_num(arg(args, 0))?, cx.to_num(arg(args, 1))?);
        host(cx).scroll_to(x, y);
        Ok(V::Undef)
    };
    "random" 1 |cx, _, args| {
        let n = cx.to_num(arg(args, 0))? as u32;
        let bytes = host(cx).random(n.min(65536));
        Ok(cx.array(bytes.iter().map(|b| V::Num((*b).into())).collect()))
    };
    "blobPut" 3 |cx, _, args| {
        let url = cx.to_string(arg(args, 0))?;
        let media = cx.to_string(arg(args, 1))?;
        let bytes = bytes_of(cx, arg(args, 2))?;
        host(cx).blob_put(&url, &media, &bytes);
        Ok(V::Undef)
    };
    "blobDrop" 1 |cx, _, args| {
        let url = cx.to_string(arg(args, 0))?;
        host(cx).blob_drop(&url);
        Ok(V::Undef)
    };
    "download" 2 |cx, _, args| {
        let url = cx.to_string(arg(args, 0))?;
        let name = cx.to_string(arg(args, 1))?;
        host(cx).download(&url, &name);
        Ok(V::Undef)
    };
    "openExternal" 1 |cx, _, args| {
        let url = cx.to_string(arg(args, 0))?;
        host(cx).open_external(&url);
        Ok(V::Undef)
    };
    "log" 2 |cx, _, args| {
        cx.log(cx.to_string(arg(args, 1))?);
        Ok(V::Undef)
    };
};

pub(super) fn install<'g>(cx: Cx<'g>) {
    let native = cx.object();
    cx.add_methods(native, NATIVE);
    super::editing::install(cx, native);
    let key = cx.symbol_for("krate.native".to_string());
    cx.define(cx.global(), key, V::Obj(native), 0);
}

fn reason(status: u32) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        301 => "Moved Permanently",
        302 => "Found",
        304 => "Not Modified",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        500 => "Internal Server Error",
        _ => "",
    }
}

impl<'g> Ctx<'g> {
    /// Calls the functions of a list; whether one of them answered true.
    fn call_hooks(&'g self, list: &RefCell<Vec<V<'g>>>, args: &[V<'g>]) -> bool {
        let all = list.borrow().clone();
        let mut any = false;
        for f in all {
            match self.call(f, V::Undef, args) {
                Ok(v) => any |= v.truthy(),
                Err(_) => self.report(),
            }
            self.run_jobs();
        }
        any
    }

    /// Animation callbacks, then observers. Whether a callback ran.
    pub fn run_frame(&'g self) -> bool {
        let dm = dom(self);
        dm.hooks.wanted.set(false);
        let now = dm.time();
        let mut ran = false;
        for (_, f) in dm.frames.take() {
            ran = true;
            if self.call(f, V::Undef, &[V::Num(now)]).is_err() {
                self.report();
            }
            self.run_jobs();
        }
        flush(self);
        self.call_hooks(&dm.hooks.frame, &[]) || ran
    }

    pub fn wants_frame(&'g self) -> bool {
        let dm = dom(self);
        !dm.frames.borrow().is_empty() || dm.hooks.wanted.get() || dm.hooks.observing.get()
    }

    /// The size, visibility or colour scheme of the viewport changed.
    pub fn environment_changed(&'g self, resized: bool) {
        let hidden = page_hidden(host(self));
        if dom(self).hidden.replace(hidden) != hidden {
            let document = node(self, host(self).document());
            let kind = self.atom("visibilitychange");
            let event = make_event(self, H::Event, kind, true, false, V::Undef);
            let _ = event.and_then(|ev| dispatch(self, document, trust(self, ev)?));
            self.run_jobs();
        }
        if resized {
            let window = V::Obj(self.global());
            let _ = fire(self, window, H::UiEvent, "resize", false);
            self.run_jobs();
        }
        self.call_hooks(&dom(self).hooks.environment, &[]);
    }

    pub fn scrolled(&'g self) {
        let document = node(self, host(self).document());
        let _ = fire(self, document, H::Event, "scroll", true);
        self.run_jobs();
        self.call_hooks(&dom(self).hooks.scrolled, &[]);
    }

    /// A part of the answer to a request, as `Logic::answer` gets it.
    pub fn answer(&'g self, id: u32, part: u32, status: u32, text: &str, data: &[u8]) {
        let to = dom(self).hooks.answer.get();
        if to.nullish() {
            return;
        }
        let (a, b, c) = match part {
            0 => {
                let headers = text
                    .lines()
                    .filter_map(|l| l.split_once(':'))
                    .flat_map(|(k, v)| [self.str(k.trim()), self.str(v.trim())])
                    .collect();
                (
                    V::Num(status.into()),
                    self.str(reason(status)),
                    self.array(headers),
                )
            }
            1 => (bytes(self, data), V::Undef, V::Undef),
            _ => (self.str(text), V::Undef, V::Undef),
        };
        let args = [V::Num(id.into()), V::Num(part.into()), a, b, c];
        if self.call(to, V::Undef, &args).is_err() {
            self.report();
        }
        self.run_jobs();
    }
}
