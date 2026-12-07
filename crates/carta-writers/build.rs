//! Generate the named character references from the vendored WHATWG data.
//!
//! Keep the crate-local data identical to the readers crate so both build independently.

#![allow(clippy::expect_used)]

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

const ENTITIES_JSON: &str = "data/entities.json";

fn main() {
    println!("cargo:rerun-if-changed={ENTITIES_JSON}");

    let source = fs::read_to_string(ENTITIES_JSON).expect("read entities.json");
    let table: BTreeMap<String, serde_json::Value> =
        serde_json::from_str(&source).expect("parse entities.json");

    let mut entities = BTreeMap::new();
    let mut legacy = BTreeSet::new();
    for (key, value) in &table {
        let Some(name) = key.strip_prefix('&') else {
            continue;
        };
        let characters = value
            .get("characters")
            .and_then(serde_json::Value::as_str)
            .expect("entity characters");
        match name.strip_suffix(';') {
            Some(name) => {
                entities.insert(name.to_owned(), characters.to_owned());
            }
            None => {
                legacy.insert(name.to_owned());
            }
        }
    }

    let mut generated = String::from("pub(crate) static ENTITIES: &[(&str, &str)] = &[\n");
    for (name, characters) in &entities {
        let _ = writeln!(generated, "    ({name:?}, {characters:?}),");
    }
    generated.push_str("];\n\npub(crate) static LEGACY_ENTITIES: &[&str] = &[\n");
    for name in &legacy {
        let _ = writeln!(generated, "    {name:?},");
    }
    generated.push_str("];\n");

    let out_dir = env::var("OUT_DIR").expect("OUT_DIR");
    fs::write(Path::new(&out_dir).join("entity_names.rs"), generated)
        .expect("write entity_names.rs");
}
