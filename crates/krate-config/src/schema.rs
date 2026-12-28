//! The JSON Schema of krate.config.* (Go internal/config/schema.go),
//! generated from the config type descriptions.

use crate::gotype::{GoType, Ty};
use crate::json::{Json, marshal_indent};
use crate::model::Config;

fn obj(items: Vec<(&str, Json)>) -> Json {
    Json::sorted_object(items.into_iter().map(|(k, v)| (k.to_string(), v)))
}

fn schema_for(t: Ty, seen: &mut Vec<&'static str>) -> Json {
    match t.deref() {
        Ty::Str => obj(vec![("type", Json::String("string".into()))]),
        Ty::Bool => obj(vec![("type", Json::String("boolean".into()))]),
        Ty::Int => obj(vec![("type", Json::String("integer".into()))]),
        Ty::Float => obj(vec![("type", Json::String("number".into()))]),
        Ty::Any => obj(vec![]),
        Ty::Map(elem) => obj(vec![
            ("type", Json::String("object".into())),
            ("additionalProperties", schema_for(elem(), seen)),
        ]),
        Ty::Slice(elem) => obj(vec![
            ("type", Json::String("array".into())),
            ("items", schema_for(elem(), seen)),
        ]),
        Ty::Struct(info) => {
            if seen.contains(&info.go_name) && !info.go_name.is_empty() {
                return obj(vec![]);
            }
            seen.push(info.go_name);
            let props: Vec<(String, Json)> = info
                .fields
                .iter()
                .filter_map(|f| f.name.map(|n| (n.to_string(), schema_for((f.ty)(), seen))))
                .collect();
            seen.pop();
            obj(vec![
                ("type", Json::String("object".into())),
                ("properties", Json::sorted_object(props)),
                ("additionalProperties", Json::Bool(false)),
            ])
        }
        Ty::Ptr(_) => unreachable!(),
    }
}

/// The JSON Schema (draft 2020-12), indented like Go's MarshalIndent.
pub fn schema_json() -> String {
    let mut seen = Vec::new();
    let Json::Object(mut pairs) = schema_for(Config::ty(), &mut seen) else {
        unreachable!()
    };
    pairs.push((
        "$schema".into(),
        Json::String("https://json-schema.org/draft/2020-12/schema".into()),
    ));
    pairs.push(("title".into(), Json::String("Krate config".into())));
    marshal_indent(&Json::sorted_object(pairs))
}
