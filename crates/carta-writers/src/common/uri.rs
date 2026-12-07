//! URI-scheme recognition and percent-escaping helpers for autolink-capable writers.

use std::fmt::Write as _;

/// Whether a string is syntactically a URI scheme: an ASCII letter followed by ASCII letters,
/// digits, or any of `+`, `-`, `.`.
#[cfg_attr(
    not(any(
        feature = "asciidoc",
        feature = "commonmark",
        feature = "gfm",
        feature = "man",
        feature = "markdown",
        feature = "mediawiki",
        feature = "plain",
        feature = "rst"
    )),
    allow(dead_code)
)]
pub(crate) fn is_uri_scheme(scheme: &str) -> bool {
    let mut chars = scheme.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_alphabetic()
        && chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '-' | '.'))
}

/// Whether `scheme` names a registered URI scheme (compared case-insensitively), per the
/// [`URI_SCHEMES`] registry. Used to decide whether an address may render as a bare autolink.
#[cfg_attr(
    not(any(
        feature = "commonmark",
        feature = "gfm",
        feature = "man",
        feature = "markdown",
        feature = "mediawiki",
        feature = "plain",
        feature = "rst"
    )),
    allow(dead_code)
)]
pub(crate) fn is_known_scheme(scheme: &str) -> bool {
    let lowered = scheme.to_ascii_lowercase();
    URI_SCHEMES.binary_search(&lowered.as_str()).is_ok()
}

/// Registered URI schemes, lowercased and sorted for binary search. Drawn from the IANA scheme
/// registry; the autolink-capable writers share this one set so their recognition cannot drift.
const URI_SCHEMES: &[&str] = &[
    "aaa",
    "aaas",
    "about",
    "acap",
    "acct",
    "acr",
    "adiumxtra",
    "admin",
    "afp",
    "afs",
    "aim",
    "app",
    "appdata",
    "apt",
    "attachment",
    "aw",
    "barion",
    "beshare",
    "bitcoin",
    "bitcoincash",
    "blob",
    "bolo",
    "browserext",
    "bzr",
    "callto",
    "cap",
    "chrome",
    "chrome-extension",
    "cid",
    "coap",
    "coaps",
    "com-eventbrite-attendee",
    "content",
    "crid",
    "cvs",
    "data",
    "dav",
    "dict",
    "did",
    "dis",
    "dlna-playcontainer",
    "dlna-playsingle",
    "dns",
    "dntp",
    "doi",
    "dtn",
    "dvb",
    "ed2k",
    "ethereum",
    "example",
    "facetime",
    "fax",
    "feed",
    "feedready",
    "file",
    "filesystem",
    "finger",
    "fish",
    "ftp",
    "geo",
    "gg",
    "git",
    "gizmoproject",
    "go",
    "gopher",
    "graph",
    "gtalk",
    "h323",
    "ham",
    "hcp",
    "http",
    "https",
    "hxxp",
    "hxxps",
    "hydrazone",
    "iax",
    "icap",
    "icon",
    "im",
    "imap",
    "info",
    "iotdisco",
    "ipn",
    "ipp",
    "ipps",
    "irc",
    "irc6",
    "ircs",
    "iris",
    "iris.beep",
    "iris.lwz",
    "iris.xpc",
    "iris.xpcs",
    "isostore",
    "itms",
    "jabber",
    "jar",
    "jms",
    "keyparc",
    "lastfm",
    "ldap",
    "ldaps",
    "lvlt",
    "magnet",
    "mailserver",
    "mailto",
    "maps",
    "market",
    "matrix",
    "message",
    "mid",
    "mms",
    "modem",
    "monero",
    "mongodb",
    "moz",
    "ms-access",
    "ms-browser-extension",
    "ms-drive-to",
    "ms-enrollment",
    "ms-excel",
    "ms-gamebarservices",
    "ms-getoffice",
    "ms-help",
    "ms-infopath",
    "ms-media-stream-id",
    "ms-officeapp",
    "ms-powerpoint",
    "ms-project",
    "ms-publisher",
    "ms-search-repair",
    "ms-secondary-screen-controller",
    "ms-secondary-screen-setup",
    "ms-settings",
    "ms-settings-airplanemode",
    "ms-settings-bluetooth",
    "ms-settings-camera",
    "ms-settings-cellular",
    "ms-settings-cloudstorage",
    "ms-settings-connectabledevices",
    "ms-settings-displays-topology",
    "ms-settings-emailandaccounts",
    "ms-settings-language",
    "ms-settings-location",
    "ms-settings-lock",
    "ms-settings-nfctransactions",
    "ms-settings-notifications",
    "ms-settings-power",
    "ms-settings-privacy",
    "ms-settings-proximity",
    "ms-settings-screenrotation",
    "ms-settings-wifi",
    "ms-settings-workplace",
    "ms-spd",
    "ms-sttoverlay",
    "ms-transit-to",
    "ms-virtualtouchpad",
    "ms-visio",
    "ms-walk-to",
    "ms-whiteboard",
    "ms-whiteboard-cmd",
    "ms-word",
    "msnim",
    "msrp",
    "msrps",
    "mtqp",
    "mumble",
    "mupdate",
    "mvn",
    "mvrp",
    "news",
    "nfs",
    "ni",
    "nih",
    "nntp",
    "notes",
    "ocf",
    "oid",
    "onenote",
    "onenote-cmd",
    "opaquelocktoken",
    "pack",
    "palm",
    "paparazzi",
    "payto",
    "pkcs11",
    "platform",
    "pop",
    "pres",
    "prospero",
    "proxy",
    "psyc",
    "pwid",
    "qb",
    "query",
    "redis",
    "rediss",
    "reload",
    "res",
    "resource",
    "rmi",
    "rsync",
    "rtmfp",
    "rtmp",
    "rtsp",
    "rtsps",
    "rtspu",
    "secondlife",
    "service",
    "session",
    "sftp",
    "sgn",
    "shttp",
    "sieve",
    "sip",
    "sips",
    "skype",
    "smb",
    "sms",
    "smtp",
    "snews",
    "snmp",
    "soap.beep",
    "soap.beeps",
    "soldat",
    "spotify",
    "ssh",
    "steam",
    "stun",
    "stuns",
    "submit",
    "svn",
    "tag",
    "teamspeak",
    "tel",
    "teliaeid",
    "telnet",
    "tftp",
    "things",
    "thismessage",
    "tip",
    "tn3270",
    "tool",
    "turn",
    "turns",
    "tv",
    "udp",
    "unreal",
    "urn",
    "ut2004",
    "v-event",
    "vemmi",
    "ventrilo",
    "view-source",
    "vnc",
    "wais",
    "webcal",
    "wpid",
    "ws",
    "wss",
    "wtai",
    "wyciwyg",
    "xcon",
    "xcon-userid",
    "xfire",
    "xmlrpc.beep",
    "xmlrpc.beeps",
    "xmpp",
    "xri",
    "ymsgr",
    "z39.50",
    "z39.50r",
    "z39.50s",
];

/// Whether `text` is an absolute URI under the RFC 3986 grammar: a scheme, then a hierarchical part
/// (an authority with optional user information and numeric port, or a bare path), then an optional
/// query and at most one fragment, each built from its permitted characters and well-formed `%XX`
/// escapes. With `allow_non_ascii`, a non-ASCII character counts as permitted wherever a
/// percent-escape may stand; otherwise it makes the URI invalid.
#[cfg_attr(
    not(any(
        feature = "asciidoc",
        feature = "commonmark",
        feature = "gfm",
        feature = "man",
        feature = "markdown",
        feature = "mediawiki",
        feature = "plain",
        feature = "rst"
    )),
    allow(dead_code)
)]
pub(crate) fn is_valid_uri(text: &str, allow_non_ascii: bool) -> bool {
    let Some((scheme, rest)) = text.split_once(':') else {
        return false;
    };
    let (rest, fragment) = rest
        .split_once('#')
        .map_or((rest, None), |(r, f)| (r, Some(f)));
    let (hierarchy, query) = rest
        .split_once('?')
        .map_or((rest, None), |(h, q)| (h, Some(q)));
    let part_valid = |part: &str, extra: &str| {
        (allow_non_ascii || part.is_ascii()) && uri_part_is_valid(part, extra)
    };
    let tail_valid = |part: Option<&str>| part.is_none_or(|part| part_valid(part, "/?"));
    if !is_uri_scheme(scheme) || !tail_valid(query) || !tail_valid(fragment) {
        return false;
    }
    match hierarchy.strip_prefix("//") {
        Some(after) => {
            let (authority, path) = after.split_at(after.find('/').unwrap_or(after.len()));
            (allow_non_ascii || authority.is_ascii())
                && is_uri_authority(authority)
                && part_valid(path, "/")
        }
        None => part_valid(hierarchy, "/"),
    }
}

/// Whether an authority is `[userinfo@]host[:port]`: user information of path characters without
/// `@`, a registered name or a bracketed IP literal, and a port of digits only.
fn is_uri_authority(authority: &str) -> bool {
    let (user, host_port) = match authority.split_once('@') {
        Some((user, rest)) => (Some(user), rest),
        None => (None, authority),
    };
    if user.is_some_and(|user| !uri_part_is_valid(user, "") || user.contains('@')) {
        return false;
    }
    let (host_valid, port) = if let Some(literal) = host_port.strip_prefix('[') {
        let Some((inside, after)) = literal.split_once(']') else {
            return false;
        };
        let port = match after {
            "" => Some(""),
            _ => after.strip_prefix(':'),
        };
        (is_ip_literal(inside), port)
    } else {
        let (host, port) = host_port
            .split_once(':')
            .map_or((host_port, ""), |(host, port)| (host, port));
        (
            uri_part_is_valid(host, "") && !host.contains([':', '@']),
            Some(port),
        )
    };
    host_valid && port.is_some_and(|port| port.chars().all(|ch| ch.is_ascii_digit()))
}

/// Whether the inside of a bracketed host is an IPv6 address (hex digits, colons, and dots for an
/// embedded IPv4 tail) or an `IPvFuture` literal (`v`, a hex version, a dot, then a payload).
fn is_ip_literal(inside: &str) -> bool {
    if let Some(future) = inside.strip_prefix(['v', 'V']) {
        let Some((version, payload)) = future.split_once('.') else {
            return false;
        };
        return !version.is_empty()
            && version.chars().all(|ch| ch.is_ascii_hexdigit())
            && !payload.is_empty()
            && payload
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || "-._~!$&'()*+,;=:".contains(ch));
    }
    inside.contains(':')
        && inside
            .chars()
            .all(|ch| ch.is_ascii_hexdigit() || matches!(ch, ':' | '.'))
}

/// Whether every character of a URI component is a path character (unreserved, sub-delimiter, `:`,
/// `@`), one of `extra`, a non-ASCII character, or the start of a two-digit `%` escape.
fn uri_part_is_valid(part: &str, extra: &str) -> bool {
    let mut chars = part.chars();
    while let Some(ch) = chars.next() {
        let valid = match ch {
            '%' => {
                chars.next().is_some_and(|ch| ch.is_ascii_hexdigit())
                    && chars.next().is_some_and(|ch| ch.is_ascii_hexdigit())
            }
            _ if !ch.is_ascii() => true,
            _ => {
                ch.is_ascii_alphanumeric() || "-._~!$&'()*+,;=:@".contains(ch) || extra.contains(ch)
            }
        };
        if !valid {
            return false;
        }
    }
    true
}

/// Whether a character must be percent-encoded before it may appear in a link destination:
/// whitespace (the ASCII controls `\t` through `\r`, the space, and the Unicode space separators)
/// and the delimiters `< > | " { } [ ] ^` and the backtick.
pub(crate) fn needs_uri_escape(ch: char) -> bool {
    matches!(
        ch,
        '\t'..='\r'
            | ' '
            | '\u{a0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200a}'
            | '\u{202f}'
            | '\u{205f}'
            | '\u{3000}'
            | '<'
            | '>'
            | '|'
            | '"'
            | '{'
            | '}'
            | '['
            | ']'
            | '^'
            | '`'
    )
}

/// Whether a link label is the visible form of the address `url`: percent-encoding each character
/// of the label that [`needs_uri_escape`] (as uppercase `%XX` escapes of its UTF-8 bytes) yields
/// exactly `url`. A label equal to an address that itself holds such a character never matches.
#[cfg_attr(
    not(any(
        feature = "asciidoc",
        feature = "commonmark",
        feature = "dokuwiki",
        feature = "gfm",
        feature = "man",
        feature = "markdown",
        feature = "mediawiki",
        feature = "org",
        feature = "rst"
    )),
    allow(dead_code)
)]
pub(crate) fn label_escapes_to(label: &str, url: &str) -> bool {
    let mut escaped = String::with_capacity(label.len());
    for ch in label.chars() {
        if needs_uri_escape(ch) {
            let mut bytes = [0; 4];
            for byte in ch.encode_utf8(&mut bytes).bytes() {
                let _ = write!(escaped, "%{byte:02X}");
            }
        } else {
            escaped.push(ch);
        }
    }
    escaped == url
}

/// Whether a string is a bare URI eligible to stand alone (as an angle-bracket autolink in
/// `CommonMark`, a bare run in plain text): it opens with a recognized scheme and is a valid URI (see
/// [`is_valid_uri`]).
#[cfg_attr(
    not(any(
        feature = "commonmark",
        feature = "gfm",
        feature = "markdown",
        feature = "plain"
    )),
    allow(dead_code)
)]
pub(crate) fn is_uri(text: &str) -> bool {
    text.split_once(':')
        .is_some_and(|(scheme, _)| is_known_scheme(scheme))
        && is_valid_uri(text, true)
}

/// Whether a single-`Str` link label is the visible form of the bare URL `url`: equal to the URL
/// itself, or to the URL with its percent-escapes decoded. A link of this shape is a bare URL; the
/// caller pairs this with the format's own URI test where the autolink form is reserved for genuine
/// URIs, and renders the encoded `url`, not the decoded label.
#[cfg_attr(not(any(feature = "latex", feature = "plain")), allow(dead_code))]
pub(crate) fn label_matches_url(label: &str, url: &str) -> bool {
    label == url || carta_core::media::percent_decode(url).as_deref() == Some(label)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_uri_requires_scheme_and_valid_charset() {
        assert!(is_uri("https://example.com/path"));
        assert!(is_uri("mailto:user@example.com"));
        assert!(!is_uri("example.com"));
        assert!(!is_uri("notascheme:value"));
        assert!(!is_uri("http://e.com/a b"));
        assert!(is_uri("http://e.com/café"));
    }

    #[test]
    fn valid_uri_follows_the_component_grammar() {
        assert!(is_valid_uri("http://u:p@h:80/a?q=/?#f/?", false));
        assert!(is_valid_uri("http://[::1]:8080/", false));
        assert!(is_valid_uri("http://[v1.x]/", false));
        assert!(is_valid_uri("mailto:a@b@c", false));
        assert!(is_valid_uri("http:///x", false));
        assert!(!is_valid_uri("http://h:port/", false));
        assert!(!is_valid_uri("http://a@b@c/", false));
        assert!(!is_valid_uri("http://[x/", false));
        assert!(!is_valid_uri("http://h/a#b#c", false));
        assert!(!is_valid_uri("http://h/a%zz", false));
        assert!(!is_valid_uri("http://h/a[b", false));
        assert!(!is_valid_uri("mailto:a\\b@c", false));
        assert!(!is_valid_uri("mailto:a\u{1}b@c", false));
        assert!(!is_valid_uri("mailto:a b@c", false));
        assert!(is_valid_uri("mailto:a\u{a0}b@c", true));
        assert!(!is_valid_uri("mailto:a\u{a0}b@c", false));
    }

    #[test]
    fn label_escapes_to_encodes_spaces_and_delimiters() {
        assert!(label_escapes_to("a b@c", "a%20b@c"));
        assert!(label_escapes_to("a\u{a0}b", "a%C2%A0b"));
        assert!(label_escapes_to("a\u{b}b", "a%0Bb"));
        assert!(label_escapes_to("a<b", "a%3Cb"));
        assert!(label_escapes_to("ab", "ab"));
        assert!(!label_escapes_to("a b", "a b"));
        assert!(!label_escapes_to("a<b", "a%3cb"));
        assert!(!label_escapes_to("aé", "a%C3%A9"));
        assert!(!label_escapes_to("a\u{2028}b", "a%E2%80%A8b"));
    }

    #[test]
    fn uri_scheme_recognition() {
        assert!(!is_uri_scheme(""));
        assert!(is_uri_scheme("http"));
        assert!(is_uri_scheme("x+y-z.w"));
        assert!(!is_uri_scheme("1abc"));
        assert!(!is_uri_scheme("ab cd"));
    }
}
