//! Generates sorted lookup tables from the vendored data files (see the data directory's README):
//! named character references from `entities.json` (only the semicolon-terminated names, keyed
//! without the leading `&` or trailing `;`) and emoji shortcodes from `emoji.json`.

#![allow(clippy::expect_used)]

use std::collections::BTreeMap;
use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

fn main() {
    println!("cargo:rerun-if-changed=data/entities.json");

    let source = fs::read_to_string("data/entities.json").expect("read data/entities.json");
    let table: BTreeMap<String, serde_json::Value> =
        serde_json::from_str(&source).expect("parse entities.json");

    let mut legacy = String::from(
        "#[cfg(feature = \"asciidoc\")]\npub(crate) static LEGACY_ENTITIES: &[(&str, &str)] = &[\n",
    );
    for (name, entity) in &table {
        if let Some(name) = name.strip_prefix('&').filter(|name| !name.ends_with(';')) {
            let characters = entity
                .get("characters")
                .and_then(serde_json::Value::as_str)
                .expect("entity characters");
            let _ = writeln!(legacy, "    ({name:?}, {characters:?}),");
        }
    }
    legacy.push_str("];\n");
    let mut entries: Vec<(String, String)> = table
        .into_iter()
        .filter_map(|(name, entity)| {
            let inner = name.strip_prefix('&')?.strip_suffix(';')?;
            let characters = entity
                .get("characters")
                .and_then(serde_json::Value::as_str)
                .expect("entity characters")
                .to_owned();
            Some((inner.to_owned(), characters))
        })
        .collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));

    let mut generated = String::from("pub(crate) static ENTITIES: &[(&str, &str)] = &[\n");
    for (name, characters) in &entries {
        let _ = writeln!(generated, "    ({name:?}, {characters:?}),");
    }
    generated.push_str("];\n");
    generated.push_str(&legacy);

    let out_dir = env::var("OUT_DIR").expect("OUT_DIR");
    fs::write(Path::new(&out_dir).join("entities_table.rs"), generated)
        .expect("write entities_table.rs");
    fs::write(Path::new(&out_dir).join("emoji_table.rs"), emoji_tables())
        .expect("write emoji_table.rs");
}

/// The name-to-emoji table sorted by name, the emoji-to-name table sorted by emoji (an emoji with
/// several names maps to its last one), and the longest emoji in bytes.
fn emoji_tables() -> String {
    println!("cargo:rerun-if-changed=data/emoji.json");
    let source = fs::read_to_string("data/emoji.json").expect("read data/emoji.json");
    let entries: Vec<(String, Vec<String>)> =
        serde_json::from_str(&source).expect("parse emoji.json");

    let mut names = BTreeMap::new();
    let mut aliases = BTreeMap::new();
    for (emoji, entry_names) in &entries {
        for name in entry_names {
            names.insert(name.as_str(), emoji.as_str());
        }
        if let Some(last) = entry_names.last() {
            aliases.insert(emoji.as_str(), last.as_str());
        }
    }
    let longest = aliases.keys().map(|emoji| emoji.len()).max().unwrap_or(0);

    let mut generated = String::from(
        "#[cfg(any(feature = \"commonmark\", feature = \"djot\"))]\n\
         static EMOJI: &[(&str, &str)] = &[\n",
    );
    for (name, emoji) in &names {
        let _ = writeln!(generated, "    ({name:?}, {emoji:?}),");
    }
    generated.push_str("];\n");
    let gate = "#[cfg(any(feature = \"commonmark\", feature = \"html\", feature = \"latex\", \
                feature = \"mediawiki\"))]\n";
    generated.push_str(gate);
    generated.push_str("static EMOJI_NAMES: &[(&str, &str)] = &[\n");
    for (emoji, name) in &aliases {
        let _ = writeln!(generated, "    ({emoji:?}, {name:?}),");
    }
    generated.push_str("];\n");
    generated.push_str(gate);
    let _ = writeln!(generated, "const LONGEST_EMOJI: usize = {longest};");
    generated
}
