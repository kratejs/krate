//! The wire vectors shared with the Go and TypeScript codecs
//! (`packages/native/wire/testdata`).

use std::fs;
use std::path::PathBuf;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use bytes::Bytes;
use krate_native_proto::wire::{Date, Frame, FrameBuffer, Payload, Reader, Value};

fn vectors() -> Vec<PathBuf> {
    let dir = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../packages/native/wire/testdata"
    );
    let mut out: Vec<PathBuf> = fs::read_dir(dir)
        .expect("the vectors are in the checkout")
        .map(|e| e.expect("entry").path())
        .filter(|p| p.extension().is_some_and(|e| e == "bin"))
        .collect();
    out.sort();
    assert!(out.len() >= 30, "only {} vectors", out.len());
    out
}

/// Reads the `.json` description: like the wire JSON, with blobs inline.
fn described(text: &str) -> Value {
    // The description has the wire's shape, so blobs become indexes first.
    let mut blobs = Vec::new();
    let mut json = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("{\"$b\":\"").or_else(|| rest.find("{\"$b\": \"")) {
        let quote = at + rest[at..].find(':').expect("colon") + 1;
        let open = quote + rest[quote..].find('"').expect("quote") + 1;
        let close = open + rest[open..].find('"').expect("quote");
        let Ok(data) = STANDARD.decode(&rest[open..close]) else {
            break;
        };
        if rest[..at].ends_with("\"$b$\":") {
            json.push_str(&rest[..close]);
            rest = &rest[close..];
            continue;
        }
        json.push_str(&rest[..quote]);
        json.push_str(&blobs.len().to_string());
        blobs.push(Bytes::from(data));
        rest = &rest[close + 1..];
    }
    json.push_str(rest);
    let mut reader = Reader::new(json.as_bytes(), &blobs);
    let value = reader.value().unwrap_or_else(|e| panic!("{e}: {json}"));
    reader.finish().expect("one value");
    value
}

#[test]
fn golden_vectors() {
    for bin in vectors() {
        let name = bin
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let data = Bytes::from(fs::read(&bin).expect("vector"));
        let frame = Frame::parse(data.clone()).unwrap_or_else(|e| panic!("{name}: {e}"));
        let value = frame
            .payload()
            .to_value()
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        let text = fs::read_to_string(bin.with_extension("json")).expect("description");
        assert_eq!(value, described(&text), "{name}");
        // The Go flag also covers Rust: neither side writes a frame that
        // only JavaScript produces.
        let flags = fs::read_to_string(bin.with_extension("flags.json")).unwrap_or_default();
        if flags.contains("\"goEncode\": false") || flags.contains("\"goEncode\":false") {
            continue;
        }
        let again = Payload::from_value(&value).expect("encodes").into_frame();
        assert_eq!(again.encode(), data, "{name}: re-encode differs");
    }
}

#[test]
fn golden_stream_in_any_chunking() {
    let mut all = Vec::new();
    let files = vectors();
    for f in &files {
        all.extend(fs::read(f).expect("vector"));
    }
    for size in [1, 7, 4096, all.len()] {
        let mut buffer = FrameBuffer::default();
        let mut n = 0;
        for chunk in all.chunks(size) {
            buffer.push(Bytes::copy_from_slice(chunk));
            while let Some(frame) = buffer.next().expect("frame") {
                frame.payload().to_value().expect("value");
                n += 1;
            }
        }
        assert!(buffer.is_empty());
        assert_eq!(n, files.len(), "chunks of {size}");
    }
}

fn frame_of(json: &str, blobs: &[&[u8]]) -> Bytes {
    let mut b = (json.len() as u32).to_be_bytes().to_vec();
    b.extend(json.as_bytes());
    b.extend((blobs.len() as u16).to_be_bytes());
    for x in blobs {
        b.extend((x.len() as u32).to_be_bytes());
        b.extend(*x);
    }
    b.into()
}

fn value(json: &str) -> Result<Value, String> {
    let frame = Frame::parse(frame_of(json, &[b"blob"])).map_err(|e| e.to_string())?;
    frame.payload().to_value().map_err(|e| e.to_string())
}

#[test]
fn depth_limit() {
    let nested = |n: usize| "[".repeat(n) + &"]".repeat(n);
    assert!(value(&nested(512)).is_ok());
    assert!(
        value(&nested(600))
            .unwrap_err()
            .contains("nesting deeper than 512")
    );
    let deep = nested(600);
    assert!(Reader::new(deep.as_bytes(), &[]).skip().is_err());
}

#[test]
fn frame_limits() {
    let mut b = FrameBuffer::default();
    b.push(Bytes::from_static(&[0xff; 4]));
    assert!(b.next().is_err(), "a huge length must be refused at once");

    let whole = frame_of("{\"a\":1}", &[&[0; 100]]);
    assert!(Frame::parse(whole.slice(..whole.len() - 1)).is_err());
    let mut long = whole.to_vec();
    long.push(0);
    assert!(Frame::parse(long.into()).is_err());

    let mut b = FrameBuffer::with_limit(50);
    b.push(whole.clone());
    assert!(b.next().is_err(), "blob over the limit");
    assert_eq!(Frame::parse(whole).expect("frame").blobs().len(), 1);
}

#[test]
fn reads_what_only_javascript_writes() {
    let s = |t: &str| Value::String(t.into());
    // Lone surrogates have no UTF-8 form.
    assert_eq!(value(r#""\ud800""#), Ok(s("\u{fffd}")));
    assert_eq!(value(r#""\ud800\u0041""#), Ok(s("\u{fffd}A")));
    assert_eq!(value(r#""\ud83d\ude00""#), Ok(s("\u{1f600}")));
    assert_eq!(value("\"\u{2028}\""), Ok(s("\u{2028}")));
    assert_eq!(value("1E5"), Ok(Value::Float(1e5)));
    match value("-0") {
        Ok(Value::Float(f)) => assert!(f == 0.0 && f.is_sign_negative()),
        other => panic!("{other:?}"),
    }
    let invalid = Frame::parse(frame_raw(b"\"a\xffb\"")).expect("frame");
    assert_eq!(invalid.payload().to_value(), Ok(s("a\u{fffd}b")));
}

fn frame_raw(json: &[u8]) -> Bytes {
    let mut b = (json.len() as u32).to_be_bytes().to_vec();
    b.extend(json);
    b.extend([0, 0]);
    b.into()
}

#[test]
fn refuses_malformed_values() {
    for bad in [
        "",
        "{",
        "[1,]",
        "[1 2]",
        "{\"a\"}",
        "{\"a\":1,}",
        "tru",
        "truex",
        "01",
        "1.",
        "\"\u{1}\"",
        "\"\\x\"",
        "\"\\u12\"",
        "1e999",
        "{\"$b\":1}",
        "{\"$b\":-1}",
        "{\"$b\":\"x\"}",
        "{\"$d\":\"nope\"}",
        "{\"$m\":{}}",
        "{\"$m\":[[1]]}",
        "{\"$s\":1}",
        "{\"$b$\":1}",
        "1 2",
    ] {
        assert!(value(bad).is_err(), "{bad} was accepted");
    }
}

#[test]
fn tags_need_to_be_the_only_key() {
    let plain = value(r#"{"$b":0,"x":2}"#).expect("plain object");
    assert_eq!(plain.get("$b"), Some(&Value::Int(0)));
    assert_eq!(
        value(r#"{"$b":0}"#),
        Ok(Value::Bytes(Bytes::from_static(b"blob")))
    );
    let user = value(r#"{"$d$":{"$d":"x"}}"#).expect("escaped object");
    assert_eq!(
        user,
        Value::Object(vec![("$d".into(), Value::String("x".into()))])
    );
}

#[test]
fn serde_types_use_the_same_encoding() {
    #[derive(serde::Serialize, serde::Deserialize, Debug, PartialEq)]
    #[serde(rename_all = "camelCase")]
    struct Note {
        note_title: String,
        at: Date,
        size: f64,
        tags: Vec<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        parent: Option<i64>,
    }
    let note = Note {
        note_title: "a\"b".into(),
        at: Date(0),
        size: 1.5e-7,
        tags: vec!["x".into()],
        parent: None,
    };
    let p = Payload::encode(&note).expect("encodes");
    assert_eq!(
        p.json(),
        r#"{"noteTitle":"a\"b","at":{"$d":"1970-01-01T00:00:00.000Z"},"size":1.5e-7,"tags":["x"]}"#
    );
    assert_eq!(p.decode::<Note>().expect("decodes"), note);

    let tagged = std::collections::BTreeMap::from([("$b", 1)]);
    let p = Payload::encode(&tagged).expect("encodes");
    assert_eq!(p.json(), r#"{"$b$":{"$b":1}}"#);
    assert_eq!(Payload::encode(&1e21).expect("encodes").json(), "1e+21");
    assert_eq!(Payload::encode(&100.0).expect("encodes").json(), "100");
    assert!(Payload::encode(&f64::NAN).is_err());
}
