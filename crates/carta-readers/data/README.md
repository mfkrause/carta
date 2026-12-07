# Vendored data

- `entities.json`: the named character reference table from the WHATWG HTML
  standard (<https://html.spec.whatwg.org/entities.json>), the authoritative
  source CommonMark cites for valid entity references. Consumed by `build.rs`,
  which generates a sorted lookup table compiled into the crate.
- `emoji.json`: emoji shortcodes from the gemoji database
  (<https://github.com/github/gemoji>, `db/emoji.json`, MIT license), reduced
  to `[emoji, [names...]]` pairs in the database's order. `build.rs` turns it
  into a name lookup table and a reverse table that maps each emoji to its
  last name. License: `LICENSE-gemoji`.
