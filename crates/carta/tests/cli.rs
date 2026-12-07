//! Offline CLI tests for format selection, I/O, and errors; requires the `cli` feature.

#![cfg(feature = "cli")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

struct Output {
    success: bool,
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

fn run(args: &[&str], stdin: &str) -> Output {
    run_bytes(args, stdin.as_bytes())
}

fn run_bytes(args: &[&str], stdin: &[u8]) -> Output {
    run_command(Command::new(env!("CARGO_BIN_EXE_carta")).args(args), stdin)
}

fn run_in(directory: &std::path::Path, args: &[&str], stdin: &str) -> Output {
    run_command(
        Command::new(env!("CARGO_BIN_EXE_carta"))
            .args(args)
            .current_dir(directory),
        stdin.as_bytes(),
    )
}

fn run_command(command: &mut Command, stdin: &[u8]) -> Output {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn carta");
    let write_result = child.stdin.take().expect("child stdin").write_all(stdin);
    // a rejected invocation can exit before reading stdin; a broken-pipe write is expected then
    if let Err(error) = write_result {
        assert_eq!(
            error.kind(),
            std::io::ErrorKind::BrokenPipe,
            "write stdin: {error}"
        );
    }
    let output = child.wait_with_output().expect("wait for carta");
    Output {
        success: output.status.success(),
        code: output.status.code(),
        stdout: String::from_utf8(output.stdout).expect("utf-8 stdout"),
        stderr: String::from_utf8(output.stderr).expect("utf-8 stderr"),
    }
}

const SAMPLE_JSON: &str = r#"{"pandoc-api-version":[1,23,1,2],"meta":{},"blocks":[{"t":"Para","c":[{"t":"Str","c":"hi"}]}]}"#;

#[test]
fn commonmark_to_html_over_stdin() {
    let result = run(&["-f", "commonmark", "-t", "html"], "# Hi\n");
    assert!(result.success, "stderr: {}", result.stderr);
    assert_eq!(result.stdout, "<h1>Hi</h1>\n");
}

#[cfg(all(
    feature = "read-commonmark",
    feature = "write-typst",
    feature = "highlight"
))]
#[test]
fn disabled_highlighting_keeps_typst_code_plain() {
    for flag in ["--syntax-highlighting=none", "--no-highlight"] {
        let output = run(
            &["-f", "commonmark", "-t", "typst", flag],
            "```rust\nlet value = 1;\n```\n",
        );
        assert!(output.success, "{}", output.stderr);
        assert_eq!(output.stdout, "```\nlet value = 1;\n```\n");
    }
}

#[cfg(all(feature = "read-commonmark", feature = "write-html"))]
#[test]
fn mathml_flag_renders_structured_math() {
    let result = run(
        &["-f", "markdown", "-t", "html", "--mathml", "--wrap=none"],
        "$x^2$\n\n$$\\frac{a}{b}$$\n",
    );
    assert!(result.success, "stderr: {}", result.stderr);
    assert_eq!(
        result.stdout,
        concat!(
            "<p><math display=\"inline\" xmlns=\"http://www.w3.org/1998/Math/MathML\">",
            "<semantics><msup><mi>x</mi><mn>2</mn></msup>",
            "<annotation encoding=\"application/x-tex\">x^2</annotation></semantics></math></p>\n",
            "<p><math display=\"block\" xmlns=\"http://www.w3.org/1998/Math/MathML\">",
            "<semantics><mfrac><mi>a</mi><mi>b</mi></mfrac>",
            "<annotation encoding=\"application/x-tex\">\\frac{a}{b}</annotation></semantics></math></p>\n",
        ),
    );
}

#[cfg(all(feature = "read-commonmark", feature = "write-html"))]
#[test]
fn webtex_selects_the_service_and_respects_later_math_flags() {
    for (flags, prefix) in [
        (vec!["--webtex"], "https://latex.codecogs.com/png.latex?"),
        (
            vec!["--webtex=https://example.test/?q="],
            "https://example.test/?q=",
        ),
        (vec!["--webtex="], ""),
        (
            vec!["--mathjax", "--webtex"],
            "https://latex.codecogs.com/png.latex?",
        ),
    ] {
        let mut arguments = vec!["-f", "markdown", "-t", "html", "--wrap=none"];
        arguments.extend(flags);
        let result = run(&arguments, "$x^2$");
        assert!(result.success, "{}", result.stderr);
        assert_eq!(
            result.stdout,
            format!(
                "<p><img style=\"vertical-align:middle\" src=\"{prefix}%5Ctextstyle%20x%5E2\" alt=\"x^2\" title=\"x^2\" class=\"math inline\" /></p>\n"
            )
        );
    }
    let result = run(
        &[
            "-f",
            "markdown",
            "-t",
            "html",
            "--webtex",
            "--mathjax",
            "--wrap=none",
        ],
        "$x^2$",
    );
    assert!(result.success, "{}", result.stderr);
    assert_eq!(
        result.stdout,
        "<p><span class=\"math inline\">\\(x^2\\)</span></p>\n"
    );
}

#[test]
fn json_round_trips_canonically() {
    let result = run(&["-f", "json", "-t", "json"], SAMPLE_JSON);
    assert!(result.success, "stderr: {}", result.stderr);
    assert_eq!(result.stdout, format!("{SAMPLE_JSON}\n"));
}

#[test]
fn json_to_html() {
    let result = run(&["-f", "json", "-t", "html"], SAMPLE_JSON);
    assert!(result.success, "stderr: {}", result.stderr);
    assert_eq!(result.stdout, "<p>hi</p>\n");
}

#[test]
fn format_aliases_are_accepted() {
    let result = run(&["-f", "markdown", "-t", "html5"], "*x*\n");
    assert!(result.success, "stderr: {}", result.stderr);
    assert_eq!(result.stdout, "<p><em>x</em></p>\n");
}

#[cfg(all(feature = "read-commonmark", feature = "write-html"))]
#[test]
fn format_specs_are_case_insensitive() {
    let result = run(&["-f", "MarkDown+SMART", "-t", "HTML5"], "\"q\"\n");
    assert!(result.success, "stderr: {}", result.stderr);
    assert_eq!(result.stdout, "<p>\u{201c}q\u{201d}</p>\n");
}

#[test]
fn reads_input_file_and_writes_output_file() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let input = dir.join("in.md");
    let output = dir.join("out.html");
    fs::write(&input, "# Hi\n").expect("write input file");

    let result = run(
        &[
            "-f",
            "commonmark",
            "-t",
            "html",
            input.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
        ],
        "",
    );
    assert!(result.success, "stderr: {}", result.stderr);
    assert!(result.stdout.is_empty(), "stdout: {}", result.stdout);
    assert_eq!(fs::read_to_string(&output).unwrap(), "<h1>Hi</h1>\n");
}

#[test]
fn unsupported_input_format_fails() {
    let result = run(&["-f", "notaformat", "-t", "html"], "x");
    assert!(!result.success);
    assert_eq!(result.code, Some(1));
    assert!(
        result.stderr.contains("unsupported format: notaformat"),
        "stderr: {}",
        result.stderr
    );
}

#[cfg(feature = "write-dokuwiki")]
#[test]
fn unsupported_extension_exits_23() {
    let result = run(&["-f", "commonmark", "-t", "dokuwiki+bogus"], "# H\n");
    assert!(!result.success);
    assert_eq!(result.code, Some(23), "stderr: {}", result.stderr);
    assert!(
        result.stderr.contains("bogus") && result.stderr.contains("dokuwiki"),
        "stderr: {}",
        result.stderr
    );
}

#[test]
fn unsupported_output_format_fails() {
    let result = run(&["-f", "commonmark", "-t", "unknown"], "x");
    assert!(!result.success);
    assert!(
        result.stderr.contains("unsupported format: unknown"),
        "stderr: {}",
        result.stderr
    );
}

#[test]
fn omitted_from_flag_defaults_to_markdown() {
    let result = run(&["-t", "html"], "\"x\"");
    assert!(result.success, "stderr: {}", result.stderr);
    assert_eq!(result.stdout, "<p>\u{201c}x\u{201d}</p>\n");
}

#[test]
fn omitted_to_flag_defaults_to_html() {
    let result = run(&["-f", "commonmark"], "x");
    assert!(result.success, "stderr: {}", result.stderr);
    assert_eq!(result.stdout, "<p>x</p>\n");
}

fn input_directory(name: &str) -> PathBuf {
    let directory = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    fs::create_dir_all(&directory).expect("create input directory");
    directory
}

#[cfg(all(feature = "read-commonmark", feature = "write-odt"))]
#[test]
fn odt_accepts_ascii_and_preserves_unicode_text() {
    let directory = input_directory("odt-ascii");
    let output = directory.join("unicode.odt");
    for target in [None, Some("ODT+native_numbering")] {
        let mut arguments = vec!["-f", "markdown", "--ascii", "-o", output.to_str().unwrap()];
        if let Some(target) = target {
            arguments.extend(["-t", target]);
        }
        let result = run(&arguments, "λ café\n");
        assert!(result.success, "stderr: {}", result.stderr);
        let bytes = fs::read(&output).unwrap();
        let parts = carta_core::container::zip::read(&bytes).unwrap();
        let content = parts
            .iter()
            .find(|part| part.name == "content.xml")
            .unwrap();
        assert!(
            std::str::from_utf8(&content.data)
                .unwrap()
                .contains("λ café")
        );
    }
    let result = run(&["-t", "html", "--ascii"], "λ café\n");
    assert_eq!(result.code, Some(2));
    assert!(
        result
            .stderr
            .contains("--ascii is only supported for ODT output")
    );
}

#[test]
fn no_format_flags_convert_markdown_to_html() {
    let result = run(&[], "*text*");
    assert!(result.success, "stderr: {}", result.stderr);
    assert_eq!(result.stdout, "<p><em>text</em></p>\n");
}

#[cfg(all(feature = "read-commonmark", feature = "write-html"))]
#[test]
fn markdown_tab_stops_change_code_spacing_and_indentation() {
    for format in ["markdown", "commonmark", "gfm"] {
        for stop in [2, 4, 8] {
            let result = run(
                &["-f", format, "-t", "html", "--tab-stop", &stop.to_string()],
                "\u{feff}```\r\né\tb\r\nxy\tz\r\n```\r\n\r\n`a\tb`\r\n\r\n\tcode\r\n",
            );
            assert!(result.success, "{}", result.stderr);
            let indented = if format == "markdown" || stop == 4 {
                "<pre><code>code</code></pre>"
            } else if stop == 2 {
                "<p>code</p>"
            } else {
                "<pre><code>    code</code></pre>"
            };
            assert_eq!(
                result.stdout,
                format!(
                    "<pre><code>é{}b\nxy{}z</code></pre>\n<p><code>a{}b</code></p>\n{indented}\n",
                    " ".repeat(stop - 1),
                    " ".repeat(stop - 2 % stop),
                    " ".repeat(stop - 2 % stop),
                ),
                "{format}, tab stop {stop}"
            );
        }
    }
}

#[cfg(all(feature = "read-commonmark", feature = "write-html"))]
#[test]
fn markdown_shortcut_switch_preserves_full_and_collapsed_references() {
    let source = "[link]; [link][]; [label][link]; ![link]\n\n[link]: /target\n";
    for format in [
        "markdown",
        "markdown_github",
        "markdown_phpextra",
        "markdown_mmd",
        "markdown_strict",
    ] {
        for enabled in [false, true] {
            let format = format!(
                "{format}-shortcut_reference_links{}",
                if enabled {
                    "+shortcut_reference_links"
                } else {
                    ""
                }
            );
            let result = run(&["-f", &format, "-t", "html", "--wrap=none"], source);
            assert!(result.success, "{}", result.stderr);
            let (shortcut, image) = if enabled {
                (
                    "<a href=\"/target\">link</a>",
                    "<img src=\"/target\" alt=\"link\" />",
                )
            } else {
                ("[link]", "![link]")
            };
            assert_eq!(
                result.stdout,
                format!(
                    "<p>{shortcut}; <a href=\"/target\">link</a>; <a href=\"/target\">label</a>; {image}</p>\n"
                ),
                "{format}"
            );
        }
    }
}

#[cfg(feature = "write-html")]
#[test]
fn html_stylesheets_link_in_order_without_reading_files() {
    for format in ["html", "HTML5", "html4", "revealjs"] {
        let result = run(
            &[
                "-t",
                format,
                "-s",
                "-c",
                "missing.css",
                "--stylesheet",
                "https://example.test/theme.css",
            ],
            "Text",
        );
        assert!(result.success, "{}", result.stderr);
        let first = result.stdout.find("href=\"missing.css\"").unwrap();
        let second = result
            .stdout
            .find("href=\"https://example.test/theme.css\"")
            .unwrap();
        assert!(first < second);
        let baseline = run(&["-t", format, "-s"], "Text");
        assert!(baseline.success, "{}", baseline.stderr);
        assert!(!baseline.stdout.contains("missing.css"));
    }
}

#[cfg(feature = "write-html")]
#[test]
fn css_reaches_custom_templates_and_resource_embedding() {
    let directory = input_directory("html-css");
    fs::write(
        directory.join("page.html"),
        "$for(css)$$css$$sep$|$endfor$:$body$",
    )
    .unwrap();
    fs::write(directory.join("theme.css"), "body { color: red; }").unwrap();
    let result = run_in(
        &directory,
        &[
            "--template",
            "page.html",
            "-c",
            "first.css",
            "-c",
            "second.css",
        ],
        "Text",
    );
    assert!(result.success, "{}", result.stderr);
    assert_eq!(result.stdout, "first.css|second.css:<p>Text</p>");
    let result = run_in(
        &directory,
        &[
            "--template",
            "page.html",
            "-V",
            "css=variable.css",
            "-c",
            "cli.css",
        ],
        "---\ncss: metadata.css\n---\nText",
    );
    assert!(result.success, "{}", result.stderr);
    assert_eq!(result.stdout, "variable.css|cli.css:<p>Text</p>");
    let result = run_in(
        &directory,
        &["-t", "HTML5", "-s", "-c", "theme.css", "--embed-resources"],
        "Text",
    );
    assert!(result.success, "{}", result.stderr);
    assert!(result.stdout.contains("body { color: red; }"));
    assert!(!result.stdout.contains("href=\"theme.css\""));
}

#[cfg(feature = "write-epub")]
#[test]
fn css_still_embeds_in_epub_output() {
    let directory = input_directory("epub-cli-css");
    fs::write(directory.join("theme.css"), "body { color: red; }").unwrap();
    let result = run_in(
        &directory,
        &["-t", "EPUB3", "-o", "book.epub", "--css", "theme.css"],
        "Text",
    );
    assert!(result.success, "{}", result.stderr);
    let bytes = fs::read(directory.join("book.epub")).unwrap();
    let parts = carta_core::container::zip::read(&bytes).unwrap();
    assert!(
        parts
            .iter()
            .any(|part| part.name == "EPUB/styles/stylesheet1.css"
                && part.data == b"body { color: red; }")
    );
    assert!(parts.iter().any(|part| part.name == "EPUB/text/ch001.xhtml"
        && String::from_utf8_lossy(&part.data).contains("href=\"../styles/stylesheet1.css\"")));
}

#[cfg(feature = "write-epub")]
#[test]
fn epub_metadata_assets_are_found_along_the_resource_path() {
    let directory = input_directory("epub-resource-path");
    fs::create_dir_all(directory.join("assets")).unwrap();
    fs::write(directory.join("assets/theme.css"), "p{}").unwrap();
    let image = "../../corpus/standalone/rectangle.png";
    let image = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(image);
    fs::copy(image, directory.join("assets/cover.png")).unwrap();
    let source = "---\ntitle: T\ncover-image: cover.png\ncss: theme.css\n---\n\nText.\n";
    let arguments = ["-o", "book.epub", "--resource-path", "assets"];
    let result = run_in(&directory, &arguments, source);
    assert!(result.success, "{}", result.stderr);
    let bytes = fs::read(directory.join("book.epub")).unwrap();
    let parts = carta_core::container::zip::read(&bytes).unwrap();
    assert!(parts.iter().any(|part| part.data == b"p{}"));
    assert!(parts.iter().any(|part| part.name.ends_with("cover.xhtml")));
}

#[test]
fn defaults_options_use_the_selected_output_format() {
    let directory = input_directory("target-option-defaults");
    fs::write(
        directory.join("settings.yaml"),
        "to: html\nstandalone: true\ncss: [theme.css]\n",
    )
    .unwrap();
    let result = run_in(
        &directory,
        &["-d", "settings.yaml", "-o", "output.txt"],
        "Text",
    );
    assert!(result.success, "{}", result.stderr);
    assert!(
        fs::read_to_string(directory.join("output.txt"))
            .unwrap()
            .contains("href=\"theme.css\"")
    );
    let result = run_in(&directory, &["-d", "settings.yaml", "-t", "plain"], "Text");
    assert_eq!(result.code, Some(2));
    assert!(result.stderr.contains("--css"));
    let result = run(&["-o", "output.txt", "--css", "missing.css"], "Text");
    assert_eq!(result.code, Some(2));
    assert!(result.stderr.contains("'markdown' output"));
}

#[cfg(feature = "highlight")]
#[test]
fn highlighting_options_reject_targets_without_highlighting() {
    for flags in [
        vec!["--highlight-style", "missing.theme"],
        vec!["--syntax-highlighting", "idiomatic"],
        vec!["--no-highlight"],
        vec!["--syntax-definition", "missing.xml"],
    ] {
        let mut arguments = vec!["-t", "plain"];
        arguments.extend(flags);
        let result = run(&arguments, "Text");
        assert_eq!(result.code, Some(2), "{}", result.stderr);
        assert!(result.stderr.contains("cannot affect 'plain' output"));
    }
}

#[test]
fn target_specific_options_fail_before_reading_files() {
    for flags in [
        vec!["--css", "missing.css"],
        vec!["--stylesheet", "missing.css"],
        vec!["--epub-cover-image", "missing.png"],
        vec!["--epub-embed-font", "missing.ttf"],
        vec!["--epub-metadata", "missing.xml"],
        vec!["--epub-subdirectory", "Book"],
        vec!["--split-level", "2"],
        vec!["--epub-chapter-level", "2"],
        vec!["--reference-doc", "missing.docx"],
        vec!["--pdf-engine", "typst"],
        vec!["--pdf-engine-opt", "--help"],
        vec!["--mathjax"],
        vec!["--katex"],
        vec!["--mathml"],
        vec!["--webtex"],
        vec!["--embed-resources"],
        vec!["--self-contained"],
    ] {
        let mut arguments = vec!["-t", "plain"];
        arguments.extend(flags);
        let result = run(&arguments, "Text");
        assert_eq!(result.code, Some(2), "{arguments:?}: {}", result.stderr);
        assert!(result.stdout.is_empty());
        assert!(
            result.stderr.contains("cannot affect 'plain' output"),
            "{}",
            result.stderr
        );
    }
    let result = run(&["-t", "html", "--css", "missing.css"], "Text");
    assert_eq!(result.code, Some(2));
    assert!(result.stderr.contains("--standalone"));
}

#[test]
fn filenames_select_readers_case_insensitively() {
    let directory = input_directory("inferred-readers");
    for (extension, source, expected) in [
        ("MD", "\"text\"", "<p>\u{201c}text\u{201d}</p>\n"),
        (
            "htm",
            "<p><strong>text</strong></p>",
            "<p><strong>text</strong></p>\n",
        ),
        ("TEX", "\\emph{text}", "<p><em>text</em></p>\n"),
        ("rst", "**text**", "<p><strong>text</strong></p>\n"),
        ("org", "Some *text*", "<p>Some <strong>text</strong></p>\n"),
        ("typ", "*text*", "<p><strong>text</strong></p>\n"),
        ("dj", "*text*", "<p><strong>text</strong></p>\n"),
        ("json", SAMPLE_JSON, "<p>hi</p>\n"),
        ("native", "[Para [Str \"hi\"]]", "<p>hi</p>\n"),
    ] {
        let path = directory.join(format!("input.{extension}"));
        fs::write(&path, source).unwrap();
        let result = run(&[path.to_str().unwrap()], "");
        assert!(result.success, "{extension}: {}", result.stderr);
        assert_eq!(result.stdout, expected, "{extension}");
        assert!(result.stderr.is_empty(), "{extension}: {}", result.stderr);
    }
}

#[test]
fn asciidoc_filenames_select_the_asciidoc_reader() {
    let directory = input_directory("inferred-asciidoc-reader");
    for extension in ["adoc", "asciidoc", "ADOC"] {
        let path = directory.join(format!("input.{extension}"));
        fs::write(&path, "= Sample\n\nA *strong* word.\n").unwrap();
        let path = path.to_str().unwrap();
        let explicit = run(&["-f", "asciidoc", "-t", "json", path], "");
        #[cfg(all(feature = "read-asciidoc", feature = "write-json"))]
        assert!(explicit.success, "{}", explicit.stderr);
        let inferred = run(&["-t", "json", path], "");
        assert_eq!(inferred.code, explicit.code, "{extension}");
        assert_eq!(inferred.stdout, explicit.stdout, "{extension}");
        assert_eq!(inferred.stderr, explicit.stderr, "{extension}");
    }
}

#[test]
fn filenames_select_writers_case_insensitively() {
    let directory = input_directory("inferred-writers");
    for (extension, expected) in [
        ("TEX", "\\emph{text}\n"),
        ("md", "*text*\n"),
        ("txt", "*text*\n"),
        ("typ", "#emph[text]\n"),
        ("dj", "_text_\n"),
        ("htm", "<p><em>text</em></p>\n"),
        ("unknown", "<p><em>text</em></p>\n"),
    ] {
        let path = directory.join(format!("output.{extension}"));
        let result = run(&["-o", path.to_str().unwrap()], "*text*");
        assert!(result.success, "{extension}: {}", result.stderr);
        assert!(result.stdout.is_empty());
        assert_eq!(fs::read_to_string(path).unwrap(), expected, "{extension}");
    }
}

#[test]
fn explicit_formats_override_filenames() {
    let directory = input_directory("explicit-formats");
    let input = directory.join("input.json");
    let output = directory.join("output.tex");
    fs::write(&input, "*text*").unwrap();
    let result = run(
        &[
            "-f",
            "commonmark",
            "-t",
            "html",
            input.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
        ],
        "",
    );
    assert!(result.success, "stderr: {}", result.stderr);
    assert_eq!(
        fs::read_to_string(output).unwrap(),
        "<p><em>text</em></p>\n"
    );
    assert!(result.stderr.is_empty());
}

#[test]
fn unknown_input_extension_warns_and_uses_markdown() {
    let directory = input_directory("unknown-input-extension");
    for name in ["input.unknown", "no-extension"] {
        let input = directory.join(name);
        fs::write(&input, "*text*").unwrap();
        let result = run(&[input.to_str().unwrap()], "");
        assert!(result.success, "stderr: {}", result.stderr);
        assert_eq!(result.stdout, "<p><em>text</em></p>\n");
        assert!(
            result.stderr.contains("defaulting to markdown"),
            "{}",
            result.stderr
        );
    }
}

#[test]
fn first_known_input_extension_selects_one_reader_for_all_files() {
    let directory = input_directory("first-known-extension");
    let unknown = directory.join("first.unknown");
    let html = directory.join("second.html");
    let markdown = directory.join("third.md");
    for path in [&unknown, &html, &markdown] {
        fs::write(path, "<p><strong>text</strong></p>").unwrap();
    }
    let result = run(
        &[
            unknown.to_str().unwrap(),
            html.to_str().unwrap(),
            markdown.to_str().unwrap(),
        ],
        "",
    );
    assert!(result.success, "stderr: {}", result.stderr);
    assert_eq!(
        result.stdout,
        "<p><strong>text</strong></p>\n<p><strong>text</strong></p>\n<p><strong>text</strong></p>\n"
    );
    assert!(result.stderr.is_empty());
}

#[test]
fn multiple_text_inputs_have_blank_line_boundaries() {
    let directory = input_directory("text-boundaries");
    let first = directory.join("first.md");
    let second = directory.join("second.md");
    fs::write(&first, "one").unwrap();
    fs::write(&second, "two").unwrap();
    let result = run(&[first.to_str().unwrap(), second.to_str().unwrap()], "");
    assert!(result.success, "stderr: {}", result.stderr);
    assert_eq!(result.stdout, "<p>one</p>\n<p>two</p>\n");
}

#[test]
fn file_scope_keeps_notes_and_internal_links_in_their_own_documents() {
    let directory = input_directory("file-scope-notes");
    fs::write(directory.join("first.md"), "# Same\n\nfirst[^n] [local](#same) [cross](second.md#same) [whole](second.md) [figure](#picture)\n\n![caption](photo.png){#picture}\n\n[^n]: first note\n").unwrap();
    fs::write(
        directory.join("second.md"),
        "# Same\n\nsecond[^n] [local](#same)\n\n[^n]: second note\n",
    )
    .unwrap();
    let result = run_in(
        &directory,
        &["--file-scope", "--wrap=none", "first.md", "second.md"],
        "",
    );
    assert!(result.success, "{}", result.stderr);
    for expected in [
        "id=\"first.md__same\"",
        "id=\"second.md__same\"",
        "id=\"second.md\"",
        "id=\"first.md__picture\"",
        "href=\"#first.md__same\"",
        "href=\"#second.md__same\"",
        "href=\"#second.md\"",
        "href=\"#first.md__picture\"",
        "first note",
        "second note",
    ] {
        assert!(
            result.stdout.contains(expected),
            "missing {expected}: {}",
            result.stdout
        );
    }
}

#[test]
fn file_scope_can_be_disabled_and_keeps_reference_definitions_separate() {
    let directory = input_directory("file-scope-definitions");
    fs::write(directory.join("first.md"), "[shared][target]").unwrap();
    fs::write(directory.join("second.md"), "[target]: https://example.com").unwrap();
    for (arguments, expected) in [
        (vec!["--file-scope"], "<p>[shared][target]</p>\n"),
        (
            vec!["--file-scope=false"],
            "<p><a href=\"https://example.com\">shared</a></p>\n",
        ),
        (
            vec!["--file-scope", "--file-scope=false"],
            "<p><a href=\"https://example.com\">shared</a></p>\n",
        ),
    ] {
        let mut arguments = arguments;
        arguments.extend(["first.md", "second.md"]);
        let result = run_in(&directory, &arguments, "");
        assert!(result.success, "{}", result.stderr);
        assert_eq!(result.stdout, expected);
    }
}

#[test]
fn reference_definitions_resolve_across_input_files() {
    let directory = input_directory("shared-reference-definitions");
    let first = directory.join("first.md");
    let second = directory.join("second.md");
    fs::write(&first, "[text][target]").unwrap();
    fs::write(&second, "[target]: https://example.com").unwrap();
    let result = run(&[first.to_str().unwrap(), second.to_str().unwrap()], "");
    assert!(result.success, "stderr: {}", result.stderr);
    assert_eq!(
        result.stdout,
        "<p><a href=\"https://example.com\">text</a></p>\n"
    );
}

#[test]
fn text_constructs_can_span_input_files() {
    let directory = input_directory("shared-code-fence");
    let first = directory.join("first.md");
    let second = directory.join("second.md");
    fs::write(&first, "```\none").unwrap();
    fs::write(&second, "two\n```").unwrap();
    let result = run(&[first.to_str().unwrap(), second.to_str().unwrap()], "");
    assert!(result.success, "stderr: {}", result.stderr);
    assert_eq!(result.stdout, "<pre><code>one\n\ntwo</code></pre>\n");
}

#[test]
fn dash_reads_stdin_at_the_given_position_and_writes_stdout() {
    let directory = input_directory("stdin-position");
    let input = directory.join("input.md");
    fs::write(&input, "file").unwrap();
    for (paths, expected) in [
        (
            ["-", input.to_str().unwrap()],
            "<p>stdin</p>\n<p>file</p>\n",
        ),
        (
            [input.to_str().unwrap(), "-"],
            "<p>file</p>\n<p>stdin</p>\n",
        ),
    ] {
        let result = run(&[paths[0], paths[1], "-o", "-"], "stdin");
        assert!(result.success, "stderr: {}", result.stderr);
        assert_eq!(result.stdout, expected);
    }
}

#[test]
fn multiple_inputs_decode_each_file_separately() {
    let directory = input_directory("input-encodings");
    let first = directory.join("first.md");
    let second = directory.join("second.md");
    fs::write(&first, "\u{e9}").unwrap();
    fs::write(&second, [0xff]).unwrap();
    let result = run(&[first.to_str().unwrap(), second.to_str().unwrap()], "");
    assert!(result.success, "stderr: {}", result.stderr);
    assert_eq!(result.stdout, "<p>\u{e9}</p>\n<p>\u{ff}</p>\n");
    assert!(result.stderr.contains(second.to_str().unwrap()));
    assert!(!result.stderr.contains(first.to_str().unwrap()));
}

#[test]
fn multiple_json_inputs_merge_blocks_and_metadata() {
    let directory = input_directory("json-inputs");
    let first = directory.join("first.json");
    let second = directory.join("second.json");
    for (path, title, body) in [(&first, "first", "one"), (&second, "second", "two")] {
        let mut document: serde_json::Value = serde_json::from_str(SAMPLE_JSON).unwrap();
        *document.pointer_mut("/meta").unwrap() =
            serde_json::json!({"title": {"t": "MetaString", "c": title}});
        *document.pointer_mut("/blocks/0/c/0/c").unwrap() = body.into();
        fs::write(path, document.to_string()).unwrap();
    }
    let result = run(
        &[
            "-t",
            "json",
            first.to_str().unwrap(),
            second.to_str().unwrap(),
        ],
        "",
    );
    assert!(result.success, "stderr: {}", result.stderr);
    let document: serde_json::Value = serde_json::from_str(&result.stdout).unwrap();
    assert_eq!(document.pointer("/meta/title/c").unwrap(), "second");
    assert_eq!(document.pointer("/blocks/0/c/0/c").unwrap(), "one");
    assert_eq!(document.pointer("/blocks/1/c/0/c").unwrap(), "two");
}

#[test]
fn input_errors_leave_the_output_file_unchanged() {
    let directory = input_directory("input-errors");
    let input = directory.join("present.md");
    let missing = directory.join("missing.md");
    let output = directory.join("output.html");
    fs::write(&input, "text").unwrap();
    fs::write(&output, "keep").unwrap();
    let result = run(
        &[
            input.to_str().unwrap(),
            missing.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
        ],
        "",
    );
    assert!(!result.success);
    assert!(
        result.stderr.contains(missing.to_str().unwrap()),
        "{}",
        result.stderr
    );
    assert_eq!(fs::read_to_string(output).unwrap(), "keep");
}

#[cfg(all(
    feature = "write-docx",
    feature = "read-docx",
    feature = "write-odt",
    feature = "read-odt",
    feature = "write-epub",
    feature = "read-epub",
    feature = "write-plain"
))]
#[test]
fn multiple_binary_inputs_combine_document_content() {
    let directory = input_directory("multiple-binary-inputs");
    for format in ["docx", "odt", "epub"] {
        let first = directory.join(format!("first.{format}"));
        let second = directory.join(format!("second.{format}"));
        for (path, source) in [(&first, "First document."), (&second, "Second document.")] {
            let result = run(
                &["-f", "markdown", "-t", format, "-o", path.to_str().unwrap()],
                source,
            );
            assert!(result.success, "{}", result.stderr);
        }
        let result = run(
            &[
                "-t",
                "plain",
                first.to_str().unwrap(),
                second.to_str().unwrap(),
            ],
            "",
        );
        assert!(result.success, "{}", result.stderr);
        assert_eq!(result.stdout, "First document.\n\nSecond document.\n");
    }
}

#[cfg(all(feature = "write-docx", feature = "read-docx", feature = "write-html"))]
#[test]
fn binary_inputs_keep_distinct_images_with_the_same_resource_name() {
    let directory = input_directory("binary-input-images");
    let images = [
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGNIYWD4DwAClAFksW0mcwAAAABJRU5ErkJggg==",
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGM4wcDwHwAEJAHIBqHEeAAAAABJRU5ErkJggg==",
    ];
    let first = directory.join("first.docx");
    let second = directory.join("second.docx");
    for (path, image) in [(&first, images[0]), (&second, images[1])] {
        let source = format!("![picture](data:image/png;base64,{image})");
        let result = run(
            &["-f", "markdown", "-t", "docx", "-o", path.to_str().unwrap()],
            &source,
        );
        assert!(result.success, "{}", result.stderr);
    }
    let result = run(
        &[
            "-t",
            "html",
            "--embed-resources",
            first.to_str().unwrap(),
            second.to_str().unwrap(),
            first.to_str().unwrap(),
        ],
        "",
    );
    assert!(result.success, "{}", result.stderr);
    assert_eq!(
        result.stdout.matches(images[0]).count(),
        2,
        "{}",
        result.stdout
    );
    assert_eq!(
        result.stdout.matches(images[1]).count(),
        1,
        "{}",
        result.stdout
    );
}

#[test]
fn repeated_stdin_is_rejected() {
    let result = run(&["-", "-"], "text");
    assert!(!result.success);
    assert!(
        result
            .stderr
            .contains("standard input can only be read once"),
        "{}",
        result.stderr
    );
}

#[test]
fn known_unsupported_output_extension_fails() {
    let directory = input_directory("unsupported-output-extension");
    let output = directory.join("output.texi");
    let result = run(&["-o", output.to_str().unwrap()], "text");
    assert!(!result.success);
    assert!(
        result.stderr.contains("unsupported format: texinfo"),
        "{}",
        result.stderr
    );
    assert!(!output.exists());
}

#[cfg(all(feature = "read-typst", feature = "write-html"))]
#[test]
fn typst_stdin_preserves_relative_image_paths() {
    for arguments in [
        &["-f", "typst", "-t", "json"][..],
        &["-f", "typst", "-t", "json", "-"][..],
    ] {
        let result = run(arguments, "#image(\"image.png\")");
        assert!(result.success, "stderr: {}", result.stderr);
        let document: serde_json::Value = serde_json::from_str(&result.stdout).unwrap();
        assert_eq!(
            document.pointer("/blocks/0/c/0/c/2/0").unwrap(),
            "image.png"
        );
    }
}

#[cfg(all(feature = "read-typst", feature = "write-html"))]
#[test]
fn each_typst_input_resolves_its_own_includes_and_images() {
    let directory = input_directory("typst-source-directories");
    let first = directory.join("first");
    let second = directory.join("second");
    for (path, text, image) in [
        (&first, "one", b"first-image".as_slice()),
        (&second, "two", b"second-image".as_slice()),
    ] {
        fs::create_dir_all(path.join("parts")).unwrap();
        fs::write(path.join("parts/part.typ"), text).unwrap();
        fs::write(path.join("image.png"), image).unwrap();
        fs::write(
            path.join("main.typ"),
            "\u{feff}\u{e9}\r\n\r\n#include \"parts/part.typ\"\r\n\r\n#image(\"image.png\")",
        )
        .unwrap();
    }
    let first = first.join("main.typ");
    let second = second.join("main.typ");
    let result = run(
        &[
            "--embed-resources",
            first.to_str().unwrap(),
            second.to_str().unwrap(),
        ],
        "",
    );
    assert!(result.success, "stderr: {}", result.stderr);
    assert!(result.stdout.contains("<p>one</p>"), "{}", result.stdout);
    assert!(result.stdout.contains("<p>two</p>"), "{}", result.stdout);
    assert!(
        result
            .stdout
            .contains("data:image/png;base64,Zmlyc3QtaW1hZ2U="),
        "{}",
        result.stdout
    );
    assert!(
        result
            .stdout
            .contains("data:image/png;base64,c2Vjb25kLWltYWdl"),
        "{}",
        result.stdout
    );
}

#[test]
fn markdown_images_keep_working_directory_paths() {
    let directory = input_directory("markdown-resource-directories");
    let first = directory.join("first.md");
    let second = directory.join("second.md");
    fs::write(&first, "![one](one.png)").unwrap();
    fs::write(&second, "![two](two.png)").unwrap();
    let result = run(
        &[
            "-f",
            "commonmark",
            first.to_str().unwrap(),
            second.to_str().unwrap(),
        ],
        "",
    );
    assert!(result.success, "stderr: {}", result.stderr);
    assert_eq!(
        result.stdout,
        "<p><img src=\"one.png\" alt=\"one\" /></p>\n<p><img src=\"two.png\" alt=\"two\" /></p>\n"
    );
}

#[test]
fn invalid_utf8_input_falls_back_to_latin1() {
    let result = run_bytes(&["-f", "commonmark", "-t", "html"], &[0xff, 0xfe]);
    assert!(result.success);
    assert!(
        result.stdout.contains("\u{ff}\u{fe}"),
        "stdout: {}",
        result.stdout
    );
    assert!(
        result
            .stderr
            .contains("not UTF-8 encoded: falling back to latin1"),
        "stderr: {}",
        result.stderr
    );
}

#[test]
fn invalid_json_input_fails() {
    let result = run(&["-f", "json", "-t", "html"], "not json");
    assert!(!result.success);
    assert!(
        result.stderr.contains("JSON error"),
        "stderr: {}",
        result.stderr
    );
}

fn lines(stdout: &str) -> Vec<&str> {
    stdout.lines().collect()
}

#[test]
fn list_input_formats_needs_no_conversion_flags() {
    let result = run(&["--list-input-formats"], "");
    assert!(result.success, "stderr: {}", result.stderr);
    let formats = lines(&result.stdout);
    for expected in [
        "commonmark",
        "commonmark_x",
        "gfm",
        "json",
        "markdown",
        "native",
    ] {
        assert!(
            formats.contains(&expected),
            "missing {expected}: {formats:?}"
        );
    }
    let mut sorted = formats.clone();
    sorted.sort_unstable();
    assert_eq!(formats, sorted, "output is not sorted");
}

#[test]
fn list_output_formats_includes_aliases() {
    let result = run(&["--list-output-formats"], "");
    assert!(result.success, "stderr: {}", result.stderr);
    let formats = lines(&result.stdout);
    for expected in [
        "html",
        "html4",
        "html5",
        "latex",
        "beamer",
        "json",
        "asciidoc",
        "asciidoctor",
        "asciidoc_legacy",
    ] {
        assert!(
            formats.contains(&expected),
            "missing {expected}: {formats:?}"
        );
    }
}

#[test]
fn list_extensions_defaults_to_markdown_dialect() {
    let result = run(&["--list-extensions"], "");
    assert!(result.success, "stderr: {}", result.stderr);
    let extensions = lines(&result.stdout);
    assert!(extensions.contains(&"+smart"), "{extensions:?}");
    assert!(extensions.contains(&"+pipe_tables"), "{extensions:?}");
    assert!(
        extensions.contains(&"-gfm_auto_identifiers"),
        "{extensions:?}"
    );
}

#[test]
fn list_extensions_reflects_the_requested_format() {
    let result = run(&["--list-extensions=commonmark"], "");
    assert!(result.success, "stderr: {}", result.stderr);
    let extensions = lines(&result.stdout);
    assert!(extensions.contains(&"+raw_html"), "{extensions:?}");
    assert!(extensions.contains(&"-smart"), "{extensions:?}");
    assert!(extensions.contains(&"-pipe_tables"), "{extensions:?}");
}

#[cfg(all(feature = "read-commonmark", feature = "write-asciidoc"))]
#[test]
fn asciidoc_writer_aliases_report_and_enforce_their_extensions() {
    for (format, expected) in [
        (
            "asciidoc",
            vec![
                "-ascii_identifiers",
                "+auto_identifiers",
                "-east_asian_line_breaks",
                "-gfm_auto_identifiers",
            ],
        ),
        ("asciidoctor", vec!["-east_asian_line_breaks"]),
        ("asciidoc_legacy", vec!["-east_asian_line_breaks"]),
    ] {
        let argument = format!("--list-extensions={format}");
        let result = run(&[&argument], "");
        assert!(result.success, "{}: {}", argument, result.stderr);
        assert_eq!(lines(&result.stdout), expected);

        for extension in [
            "auto_identifiers",
            "ascii_identifiers",
            "east_asian_line_breaks",
            "gfm_auto_identifiers",
        ] {
            for sign in ['+', '-'] {
                let target = format!("{format}{sign}{extension}");
                let result = run(&["-f", "markdown", "-t", &target], "# Title\n");
                let accepted = format == "asciidoc" || extension == "east_asian_line_breaks";
                assert_eq!(result.success, accepted, "{target}: {}", result.stderr);
            }
        }
    }
}

#[test]
fn list_extensions_rejects_an_unknown_format() {
    let result = run(&["--list-extensions=bogus"], "");
    assert!(!result.success);
    assert!(
        result.stderr.contains("unsupported format: bogus"),
        "stderr: {}",
        result.stderr
    );
}

#[test]
fn list_extensions_rejects_a_toggle_outside_the_format_set() {
    let result = run(&["--list-extensions=rst+pipe_tables"], "");
    assert!(!result.success);
    assert!(
        result.stderr.contains("pipe_tables") && result.stderr.contains("rst"),
        "stderr: {}",
        result.stderr
    );
}

#[test]
fn list_extensions_lists_exactly_the_rst_accepted_set() {
    let result = run(&["--list-extensions=rst"], "");
    assert!(result.success, "stderr: {}", result.stderr);
    assert_eq!(
        lines(&result.stdout),
        vec![
            "-ascii_identifiers",
            "+auto_identifiers",
            "-east_asian_line_breaks",
            "-gfm_auto_identifiers",
            "-literate_haskell",
            "-smart",
        ]
    );
}

#[test]
fn list_extensions_reports_github_reader_defaults() {
    let result = run(&["--list-extensions=markdown_github"], "");
    assert!(result.success, "stderr: {}", result.stderr);
    let extensions = lines(&result.stdout);
    assert!(
        extensions.contains(&"+shortcut_reference_links"),
        "{extensions:?}"
    );
    assert!(
        extensions.contains(&"+space_in_atx_header"),
        "{extensions:?}"
    );
}

#[cfg(all(feature = "read-ipynb", feature = "write-markdown"))]
#[test]
fn extract_media_writes_files_and_rewrites_references() {
    const NOTEBOOK: &str = r#"{"cells":[{"cell_type":"code","execution_count":1,"metadata":{},"outputs":[{"output_type":"display_data","data":{"image/png":"iVBORw0KGgoAAAANSUhEUg=="},"metadata":{}}],"source":["draw()"]}],"metadata":{"kernelspec":{"display_name":"Python 3","language":"python","name":"python3"}},"nbformat":4,"nbformat_minor":5}"#;

    // absolute path: the subprocess resolves it against its own working directory
    let media_dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("extract-media");
    let _ = fs::remove_dir_all(&media_dir);

    let bytes = carta::media::base64_decode("iVBORw0KGgoAAAANSUhEUg==").unwrap();
    let name = carta::media::content_addressed_name("image/png", &bytes);

    let extract_arg = format!("--extract-media={}", media_dir.display());
    let result = run(
        &["-f", "ipynb", "-t", "markdown", extract_arg.as_str()],
        NOTEBOOK,
    );
    assert!(result.success, "stderr: {}", result.stderr);

    // Resource references use forward slashes on every platform; avoid `Path::join`.
    let extracted = media_dir.join(&name);
    let extracted_ref = carta::media::extracted_path(&media_dir.to_string_lossy(), &name);
    assert!(
        result.stdout.contains(&extracted_ref),
        "stdout missing extracted path {extracted_ref}:\n{}",
        result.stdout
    );
    let written = fs::read(&extracted).expect("extracted media file");
    assert_eq!(written, bytes);
}

#[cfg(all(
    feature = "read-commonmark",
    feature = "write-latex",
    feature = "standalone"
))]
#[test]
fn extract_media_decodes_data_images_in_the_body_and_metadata() {
    let directory = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("extract-data-images");
    let _ = fs::remove_dir_all(&directory);
    let argument = format!("--extract-media={}", directory.display());
    let result = run(
        &["-f", "markdown", "-t", "latex", "-s", &argument],
        "---\ntitle: '![title](data:image/png,%FF%00)'\n---\n\n![body](data:image/png;base64,/wA=)\n",
    );
    assert!(result.success, "{}", result.stderr);
    let name = carta::media::content_addressed_name("image/png", &[255, 0]);
    // LaTeX converts Windows path separators to forward slashes.
    let reference =
        carta::media::extracted_path(&directory.to_string_lossy(), &name).replace('\\', "/");
    assert_eq!(
        result.stdout.matches(&reference).count(),
        2,
        "{}",
        result.stdout
    );
    assert!(!result.stdout.contains("data:image"));
    assert_eq!(fs::read(directory.join(name)).unwrap(), [255, 0]);
    assert_eq!(fs::read_dir(&directory).unwrap().count(), 1);
}

#[cfg(all(feature = "write-latex", feature = "write-beamer"))]
#[test]
fn tex_output_saves_embedded_images_beside_the_output_file() {
    let directory = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("tex-data-images");
    let _ = fs::remove_dir_all(&directory);
    let name = carta::media::content_addressed_name("image/png", &[255, 0]);
    for format in ["latex", "beamer"] {
        let folder = directory.join(format);
        fs::create_dir_all(&folder).unwrap();
        let output = folder.join("document.tex");
        let result = run(
            &[
                "-f",
                "markdown",
                "-t",
                format,
                "-o",
                output.to_str().unwrap(),
            ],
            "![one](data:image/png,%FF%00)\n\n![two](DATA:IMAGE/PNG;BASE64,/wA=)\n\n![local](local.png)\n",
        );
        assert!(result.success, "{}", result.stderr);
        let source = fs::read_to_string(&output).unwrap();
        assert_eq!(
            source.matches(&format!("media/{name}")).count(),
            2,
            "{source}"
        );
        assert!(source.contains("{local.png}"), "{source}");
        assert!(!source.contains("data:image"), "{source}");
        assert_eq!(
            fs::read(folder.join("media").join(&name)).unwrap(),
            [255, 0]
        );
        assert_eq!(fs::read_dir(folder.join("media")).unwrap().count(), 1);
    }
}

#[cfg(feature = "write-html")]
#[test]
fn embed_resources_inlines_local_images_as_data_uris() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("embed-resources");
    let assets = dir.join("assets");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&assets).expect("create asset dir");
    fs::write(assets.join("logo.png"), b"PNGDATA-abc").expect("write asset");

    let resource_arg = format!("--resource-path={}", assets.display());
    let result = run(
        &[
            "-f",
            "commonmark",
            "-t",
            "html",
            "--embed-resources",
            resource_arg.as_str(),
            "--wrap=none",
        ],
        "![logo](logo.png)\n",
    );
    assert!(result.success, "stderr: {}", result.stderr);
    assert_eq!(
        result.stdout,
        "<p><img role=\"img\" aria-label=\"logo\" \
         src=\"data:image/png;base64,UE5HREFUQS1hYmM=\" alt=\"logo\" /></p>\n"
    );
}

#[cfg(feature = "write-markdown")]
#[test]
fn embed_resources_rejects_non_html_output() {
    let result = run(
        &["-f", "commonmark", "-t", "markdown", "--embed-resources"],
        "![logo](logo.png)\n",
    );
    assert_eq!(result.code, Some(2));
    assert!(result.stderr.contains("--embed-resources"));
    assert!(result.stdout.is_empty());
}

#[cfg(all(feature = "write-html", feature = "fetch"))]
#[test]
fn embed_resources_fetches_a_remote_image_over_http() {
    use std::io::Read;
    use std::net::TcpListener;

    let targets = if cfg!(feature = "write-epub") {
        vec!["html", "epub3"]
    } else {
        vec!["html"]
    };
    for target in targets {
        // loopback server stands in for a remote host; exercises the fetch path without leaving the machine
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept connection");
            let mut request = Vec::new();
            let mut byte = [0u8; 1];
            while stream.read(&mut byte).unwrap_or(0) == 1 {
                request.push(byte[0]);
                if request.ends_with(b"\r\n\r\n") {
                    break;
                }
            }
            let body = b"PNGDATA-xyz";
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            stream
                .write_all(response.as_bytes())
                .expect("write headers");
            stream.write_all(body).expect("write body");
        });

        let url = format!("http://{addr}/logo.png");
        let markdown = if target == "html" {
            format!("![logo]({url})\n")
        } else {
            format!("---\ntitle: '![title]({url})'\n---\n\n# Chapter\n\n![logo]({url})\n")
        };
        let directory = input_directory("remote-epub-image");
        let output = directory.join("book.epub");
        let mut arguments = vec![
            "-f",
            if target == "html" {
                "commonmark"
            } else {
                "markdown"
            },
            "-t",
            target,
            "--wrap=none",
        ];
        if target == "html" {
            arguments.push("--embed-resources");
        } else {
            arguments.extend(["-o", output.to_str().unwrap()]);
        }
        let result = run(&arguments, &markdown);
        handle.join().expect("server thread");

        assert!(result.success, "stderr: {}", result.stderr);
        if target == "html" {
            assert_eq!(
                result.stdout,
                "<p><img role=\"img\" aria-label=\"logo\" \
         src=\"data:image/png;base64,UE5HREFUQS14eXo=\" alt=\"logo\" /></p>\n"
            );
        } else {
            #[cfg(feature = "write-epub")]
            {
                let bytes = fs::read(output).unwrap();
                let entries = carta_core::container::zip::read(&bytes).unwrap();
                let images: Vec<_> = entries
                    .iter()
                    .filter(|entry| entry.name.contains("/media/"))
                    .collect();
                assert_eq!(images.len(), 1);
                assert_eq!(images[0].data, b"PNGDATA-xyz");
                let title = entries
                    .iter()
                    .find(|entry| entry.name == "EPUB/text/title_page.xhtml")
                    .unwrap();
                assert!(
                    std::str::from_utf8(&title.data)
                        .unwrap()
                        .contains("src=\"../media/file0.png\"")
                );
            }
        }
    }
}

#[cfg(feature = "write-html")]
#[test]
fn self_contained_implies_standalone_and_warns() {
    let result = run(
        &["-f", "commonmark", "-t", "html", "--self-contained"],
        "# Title\n",
    );
    assert!(result.success, "stderr: {}", result.stderr);
    assert!(
        result.stderr.contains("--self-contained is deprecated"),
        "stderr: {}",
        result.stderr
    );
    assert!(
        result.stdout.contains("<!DOCTYPE html>"),
        "stdout: {}",
        result.stdout
    );
}

const TWO_HEADINGS: &str = "# One\n\n## Two\n";

#[cfg(feature = "write-html")]
#[test]
fn standalone_wraps_in_template() {
    let fragment = run(&["-f", "commonmark", "-t", "html"], TWO_HEADINGS);
    assert!(fragment.success, "stderr: {}", fragment.stderr);
    assert!(!fragment.stdout.contains("<html"), "{}", fragment.stdout);

    let standalone = run(&["-f", "commonmark", "-t", "html", "-s"], TWO_HEADINGS);
    assert!(standalone.success, "stderr: {}", standalone.stderr);
    assert!(
        standalone.stdout.contains("<!DOCTYPE html>")
            && standalone.stdout.contains("<html")
            && standalone.stdout.contains("<head>"),
        "{}",
        standalone.stdout
    );
}

#[cfg(feature = "write-html")]
#[test]
fn toc_is_included_with_flag() {
    let without = run(&["-f", "commonmark", "-t", "html", "-s"], TWO_HEADINGS);
    assert!(without.success, "stderr: {}", without.stderr);
    assert!(
        !without.stdout.contains("<nav id=\"TOC\""),
        "{}",
        without.stdout
    );

    let with = run(
        &["-f", "commonmark", "-t", "html", "-s", "--toc"],
        TWO_HEADINGS,
    );
    assert!(with.success, "stderr: {}", with.stderr);
    assert!(
        with.stdout.contains("<nav id=\"TOC\" role=\"doc-toc\">"),
        "{}",
        with.stdout
    );
    let nav = toc_nav(&with.stdout);
    assert!(nav.contains("One") && nav.contains("Two"), "{nav}");
}

#[cfg(feature = "write-html")]
#[test]
fn toc_depth_limits_listed_levels() {
    let result = run(
        &[
            "-f",
            "commonmark",
            "-t",
            "html",
            "-s",
            "--toc",
            "--toc-depth=1",
        ],
        TWO_HEADINGS,
    );
    assert!(result.success, "stderr: {}", result.stderr);
    let nav = toc_nav(&result.stdout);
    assert!(nav.contains("One"), "{nav}");
    assert!(!nav.contains("Two"), "{nav}");
}

#[cfg(feature = "write-html")]
fn toc_nav(stdout: &str) -> &str {
    let start = stdout.find("<nav id=\"TOC\"").expect("TOC nav present");
    let end = stdout[start..].find("</nav>").expect("TOC nav closed");
    &stdout[start..start + end]
}

#[cfg(feature = "write-html")]
#[test]
fn number_sections_prefixes_headings() {
    let result = run(&["-f", "commonmark", "-t", "html", "-N"], TWO_HEADINGS);
    assert!(result.success, "stderr: {}", result.stderr);
    assert!(
        result.stdout.contains("data-number=\"1\"")
            && result.stdout.contains("data-number=\"1.1\"")
            && result.stdout.contains("class=\"header-section-number\""),
        "{}",
        result.stdout
    );

    let plain = run(&["-f", "commonmark", "-t", "html"], TWO_HEADINGS);
    assert!(plain.success, "stderr: {}", plain.stderr);
    assert!(!plain.stdout.contains("data-number"), "{}", plain.stdout);
}

#[cfg(feature = "write-html")]
#[test]
fn number_offset_numbers_body_and_contents_without_number_sections() {
    let result = run(
        &[
            "-f",
            "commonmark",
            "-t",
            "html",
            "-s",
            "--toc",
            "--number-offset=2",
        ],
        TWO_HEADINGS,
    );
    assert!(result.success, "stderr: {}", result.stderr);
    assert!(
        result.stdout.contains("<h1 data-number=\"3\"")
            && result.stdout.contains("<h2 data-number=\"3.1\""),
        "{}",
        result.stdout
    );
    let nav = toc_nav(&result.stdout);
    assert!(nav.contains("toc-section-number\">3.1<"), "{nav}");

    for (arguments, numbered) in [
        (["--number-sections=false", "--number-offset=2"], true),
        (["--number-offset=2", "--number-sections=false"], false),
    ] {
        let result = run(
            &[&["-f", "commonmark", "-t", "html"][..], &arguments].concat(),
            TWO_HEADINGS,
        );
        assert!(result.success, "stderr: {}", result.stderr);
        assert_eq!(
            result.stdout.contains("data-number=\"3\""),
            numbered,
            "{arguments:?}: {}",
            result.stdout
        );
    }

    let invalid = run(
        &["-f", "commonmark", "-t", "html", "--number-offset=1,,2"],
        TWO_HEADINGS,
    );
    assert!(!invalid.success, "{}", invalid.stdout);
}

#[cfg(feature = "write-docbook")]
#[test]
fn top_level_division_names_the_outermost_sections() {
    for (division, outer, inner) in [
        ("section", "section", "section"),
        ("chapter", "chapter", "section"),
        ("part", "part", "chapter"),
    ] {
        let result = run(
            &[
                "-f",
                "commonmark",
                "-t",
                "docbook",
                &format!("--top-level-division={division}"),
            ],
            TWO_HEADINGS,
        );
        assert!(result.success, "stderr: {}", result.stderr);
        assert!(
            result.stdout.starts_with(&format!("<{outer} xmlns="))
                && result.stdout.contains(&format!("<{inner}>"))
                && result.stdout.trim_end().ends_with(&format!("</{outer}>")),
            "{division}: {}",
            result.stdout
        );
    }
}

#[cfg(all(
    feature = "write-latex",
    feature = "write-html",
    feature = "write-plain"
))]
#[test]
fn division_and_section_options_apply_to_every_target() {
    let latex = run(
        &[
            "-f",
            "commonmark",
            "-t",
            "latex",
            "--top-level-division=chapter",
        ],
        "# A\n",
    );
    assert_eq!(latex.stdout, "\\chapter{A}\n", "{}", latex.stderr);
    let html = run(
        &["-f", "commonmark", "-t", "html", "--section-divs"],
        "# A\n",
    );
    assert_eq!(
        html.stdout, "<section class=\"level1\">\n<h1>A</h1>\n</section>\n",
        "{}",
        html.stderr
    );
    let plain = run(
        &["-t", "plain", "--top-level-division=part", "--section-divs"],
        "Text",
    );
    assert_eq!(plain.stdout, "Text\n", "{}", plain.stderr);
}

#[cfg(feature = "write-native")]
#[test]
fn shift_heading_level_by_relevels_the_document() {
    let deeper = run(
        &[
            "-f",
            "commonmark",
            "-t",
            "native",
            "--shift-heading-level-by=1",
        ],
        TWO_HEADINGS,
    );
    assert!(deeper.success, "stderr: {}", deeper.stderr);
    assert!(
        deeper.stdout.contains("Header 2") && deeper.stdout.contains("Header 3"),
        "{}",
        deeper.stdout
    );
}

#[cfg(all(feature = "write-json", feature = "read-commonmark"))]
#[test]
fn shift_heading_level_by_lifts_the_leading_heading_into_the_title() {
    let result = run(
        &[
            "-f",
            "commonmark",
            "-t",
            "json",
            "--shift-heading-level-by=-1",
        ],
        "# One\n\ntext\n\n## Two\n",
    );
    assert!(result.success, "stderr: {}", result.stderr);
    assert_eq!(
        result.stdout.trim_end(),
        concat!(
            r#"{"pandoc-api-version":[1,23,1,2],"#,
            r#""meta":{"title":{"t":"MetaInlines","c":[{"t":"Str","c":"One"}]}},"#,
            r#""blocks":[{"t":"Para","c":[{"t":"Str","c":"text"}]},"#,
            r#"{"t":"Header","c":[1,["",[],[]],[{"t":"Str","c":"Two"}]]}]}"#,
        )
    );
}

#[cfg(feature = "write-markdown")]
#[test]
fn wrap_none_keeps_single_line() {
    let input = "one two three four five six seven eight nine ten eleven twelve\n";
    let result = run(
        &["-f", "commonmark", "-t", "markdown", "--wrap=none"],
        input,
    );
    assert!(result.success, "stderr: {}", result.stderr);
    assert_eq!(result.stdout, input);
}

#[cfg(feature = "write-markdown")]
#[test]
fn wrap_auto_reflows_at_columns() {
    let input = "one two three four five six seven eight nine ten eleven twelve\n";
    let result = run(
        &[
            "-f",
            "commonmark",
            "-t",
            "markdown",
            "--wrap=auto",
            "--columns=20",
        ],
        input,
    );
    assert!(result.success, "stderr: {}", result.stderr);
    let output_lines = lines(&result.stdout);
    assert!(output_lines.len() > 1, "{}", result.stdout);
    assert!(
        output_lines.iter().all(|line| line.len() <= 20),
        "{}",
        result.stdout
    );
    assert_eq!(
        result.stdout.replace('\n', " ").trim_end(),
        input.trim_end()
    );
}

#[cfg(feature = "write-html")]
#[test]
fn metadata_flag_sets_title() {
    let result = run(
        &["-f", "commonmark", "-t", "html", "-s", "-M", "title:Hello"],
        "body text\n",
    );
    assert!(result.success, "stderr: {}", result.stderr);
    assert!(
        result.stdout.contains("<title>Hello</title>"),
        "{}",
        result.stdout
    );
}

#[cfg(feature = "write-html")]
#[test]
fn variable_flag_is_applied() {
    let result = run(
        &["-f", "commonmark", "-t", "html", "-s", "-V", "lang:fr"],
        "body text\n",
    );
    assert!(result.success, "stderr: {}", result.stderr);
    assert!(result.stdout.contains("lang=\"fr\""), "{}", result.stdout);
}

#[cfg(feature = "write-html")]
#[test]
fn metadata_file_is_read() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let metadata_file = dir.join("metadata.yaml");
    fs::write(&metadata_file, "title: FromFile\n").expect("write metadata file");

    let result = run(
        &[
            "-f",
            "commonmark",
            "-t",
            "html",
            "-s",
            "--metadata-file",
            metadata_file.to_str().unwrap(),
        ],
        "body text\n",
    );
    assert!(result.success, "stderr: {}", result.stderr);
    assert!(
        result.stdout.contains("<title>FromFile</title>"),
        "{}",
        result.stdout
    );
}

#[cfg(all(
    feature = "read-commonmark",
    feature = "write-json",
    feature = "metadata-file"
))]
#[test]
fn metadata_file_honors_east_asian_breaks_and_keeps_literal_overrides() {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("wide-metadata.yaml");
    fs::write(&path, "title: |\n  中\n  文\n").unwrap();
    for (format, expected) in [
        (
            "markdown+east_asian_line_breaks",
            serde_json::json!([{"t":"Str","c":"中"},{"t":"Str","c":"文"}]),
        ),
        (
            "markdown-east_asian_line_breaks",
            serde_json::json!([{"t":"Str","c":"中"},{"t":"SoftBreak"},{"t":"Str","c":"文"}]),
        ),
        (
            "markdown+east_asian_line_breaks+hard_line_breaks",
            serde_json::json!([{"t":"Str","c":"中"},{"t":"LineBreak"},{"t":"Str","c":"文"}]),
        ),
        (
            "markdown+east_asian_line_breaks+ignore_line_breaks",
            serde_json::json!([{"t":"Str","c":"中文"}]),
        ),
    ] {
        let result = run(
            &[
                "-f",
                format,
                "-t",
                "json",
                "--metadata-file",
                path.to_str().unwrap(),
                "-M",
                "literal=中\n文",
            ],
            "body\n",
        );
        assert!(result.success, "{}", result.stderr);
        let document: serde_json::Value = serde_json::from_str(&result.stdout).unwrap();
        assert_eq!(document["meta"]["title"]["c"][0]["c"], expected);
        assert_eq!(document["meta"]["literal"]["c"], "中\n文");
    }
}

#[cfg(all(
    feature = "read-commonmark",
    feature = "write-json",
    feature = "metadata-file"
))]
#[test]
fn metadata_files_use_the_selected_markdown_variant() {
    let directory = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    for (extension, source) in [
        ("yaml", "script: 'x^2^'\ncode: '`  code  `'\n"),
        ("json", r#"{"script":"x^2^","code":"`  code  `"}"#),
    ] {
        let path = directory.join(format!("variant-metadata.{extension}"));
        fs::write(&path, source).unwrap();
        for (format, superscript, code) in [
            ("markdown", true, "code"),
            ("markdown-superscript", false, "code"),
            ("markdown_mmd", true, "code"),
            ("commonmark", false, " code "),
            ("commonmark_x", true, " code "),
            ("gfm", false, " code "),
        ] {
            let result = run(
                &[
                    "-f",
                    format,
                    "-t",
                    "json",
                    "--metadata-file",
                    path.to_str().unwrap(),
                ],
                "body\n",
            );
            assert!(result.success, "{}", result.stderr);
            let document: serde_json::Value = serde_json::from_str(&result.stdout).unwrap();
            let script = if superscript {
                serde_json::json!([{"t":"Str","c":"x"},{"t":"Superscript","c":[{"t":"Str","c":"2"}]}])
            } else {
                serde_json::json!([{"t":"Str","c":"x^2^"}])
            };
            assert_eq!(document["meta"]["script"]["c"], script, "{format}");
            assert_eq!(document["meta"]["code"]["c"][0]["c"][1], code, "{format}");
        }
    }
}

#[cfg(feature = "write-html")]
#[test]
fn template_flag_overrides_default() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let template_file = dir.join("marker-template.html");
    fs::write(&template_file, "MARKER-BEFORE $body$ MARKER-AFTER\n").expect("write template file");

    let result = run(
        &[
            "-f",
            "commonmark",
            "-t",
            "html",
            "--template",
            template_file.to_str().unwrap(),
        ],
        "body text\n",
    );
    assert!(result.success, "stderr: {}", result.stderr);
    assert_eq!(
        result.stdout,
        "MARKER-BEFORE <p>body text</p> MARKER-AFTER\n"
    );
}

#[cfg(feature = "write-html")]
#[test]
fn print_default_template_emits_template() {
    let result = run(&["-D", "html"], "");
    assert!(result.success, "stderr: {}", result.stderr);
    assert!(
        result.stdout.contains("$body$") && result.stdout.contains("<!DOCTYPE html>"),
        "{}",
        result.stdout
    );
}

#[test]
fn closed_stdout_pipe_exits_cleanly() {
    use std::io::Read;
    let big = "# H\n\nparagraph text here\n\n".repeat(20_000);
    let mut child = Command::new(env!("CARGO_BIN_EXE_carta"))
        .args(["-f", "commonmark", "-t", "html"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn carta");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(big.as_bytes())
        .ok();
    let mut stdout = child.stdout.take().expect("stdout");
    let mut buf = [0u8; 64];
    let _ = stdout.read(&mut buf);
    drop(stdout);
    let output = child.wait_with_output().expect("wait");
    assert!(
        output.status.success(),
        "expected clean exit on closed pipe"
    );
    assert!(
        output.stderr.is_empty(),
        "stderr not empty: {:?}",
        output.stderr
    );
}

#[cfg(all(feature = "read-commonmark", feature = "write-asciidoc"))]
#[test]
fn asciidoc_flavors_select_their_math_syntax() {
    for (format, expected) in [
        ("asciidoc", "a latexmath:[x] b\n"),
        ("asciidoctor", "a latexmath:[x] b\n"),
        ("asciidoc_legacy", "a latexmath:[$x$] b\n"),
    ] {
        let result = run(&["-f", "markdown", "-t", format], "a $x$ b\n");
        assert!(result.success, "{}", result.stderr);
        assert_eq!(result.stdout, expected);
    }
}

#[cfg(all(feature = "read-commonmark", feature = "write-json"))]
#[test]
fn program_filename_selects_literate_input() {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("program.lhs");
    fs::write(&path, "> square x = x * x\n").unwrap();
    let result = run(&["-t", "json", path.to_str().unwrap()], "");
    assert!(result.success, "{}", result.stderr);
    let document: serde_json::Value = serde_json::from_str(&result.stdout).unwrap();
    assert_eq!(document["blocks"][0]["t"], "CodeBlock");
    assert_eq!(document["blocks"][0]["c"][1], "square x = x * x");
}

#[cfg(all(
    feature = "read-commonmark",
    feature = "write-html",
    feature = "highlight"
))]
#[test]
fn literate_html_highlights_track_markers_and_keeps_the_code_identifier() {
    let directory =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../carta-highlight/data/syntax-copyleft");
    let program = directory.join("haskell.xml");
    let literate = directory.join("literate-haskell.xml");
    let result = run(
        &[
            "-f",
            "markdown+lhs",
            "-t",
            "html+lhs",
            "--syntax-definition",
            program.to_str().unwrap(),
            "--syntax-definition",
            literate.to_str().unwrap(),
        ],
        "> x = 1\n",
    );
    assert!(result.success, "{}", result.stderr);
    assert!(
        result.stdout.contains("sourceCode literatehaskell"),
        "{}",
        result.stdout
    );
    assert!(result.stdout.contains("&gt;"), "{}", result.stdout);
    assert!(result.stdout.contains("id=\"cb1-1\""), "{}", result.stdout);
}

#[cfg(all(
    feature = "read-commonmark",
    feature = "write-latex",
    feature = "write-beamer",
    feature = "standalone"
))]
#[test]
fn standalone_literate_code_defines_its_environment() {
    for target in ["latex+lhs", "beamer+lhs"] {
        let result = run(
            &[
                "-f",
                "markdown+lhs",
                "-t",
                target,
                "-s",
                "--syntax-highlighting",
                "none",
            ],
            "> x = 1\n",
        );
        assert!(result.success, "{}", result.stderr);
        assert!(
            result.stdout.contains("\\usepackage{listings}"),
            "{}",
            result.stdout
        );
        assert!(
            result.stdout.contains("\\lstnewenvironment{code}"),
            "{}",
            result.stdout
        );
        assert!(
            result.stdout.contains("\\begin{code}\nx = 1\n\\end{code}"),
            "{}",
            result.stdout
        );
    }
}

#[cfg(all(feature = "read-commonmark", feature = "write-html"))]
#[test]
fn rebased_inputs_keep_cross_file_links_and_embed_their_own_images() {
    let directory = input_directory("rebased-input-resources");
    let first = directory.join("first # percent");
    let second = directory.join("second");
    fs::create_dir_all(&first).unwrap();
    fs::create_dir_all(&second).unwrap();
    fs::write(
        first.join("doc.md"),
        "[shared] [local](local.md)\n\n![first](image.png)",
    )
    .unwrap();
    fs::write(
        second.join("doc.md"),
        "[shared]: shared.md\n\n![second](image.png)",
    )
    .unwrap();
    fs::write(first.join("image.png"), b"A").unwrap();
    fs::write(second.join("image.png"), b"B").unwrap();
    let output = run_in(
        &directory,
        &[
            "-f",
            "markdown+rebase_relative_paths",
            "-t",
            "html",
            "--embed-resources",
            "--wrap=none",
            "first # percent/doc.md",
            "second/doc.md",
        ],
        "",
    );
    assert!(output.success, "{}", output.stderr);
    for expected in [
        "href=\"second/shared.md\"",
        "href=\"first%20%23%20percent/local.md\"",
        "src=\"data:image/png;base64,QQ==\"",
        "src=\"data:image/png;base64,Qg==\"",
    ] {
        assert!(
            output.stdout.contains(expected),
            "{expected}: {}",
            output.stdout
        );
    }
}

#[test]
fn file_scope_resolves_relative_input_paths_before_linking_headers() {
    let directory = input_directory("file-scope-relative-paths");
    fs::create_dir_all(directory.join("one")).unwrap();
    fs::create_dir_all(directory.join("two")).unwrap();
    fs::write(directory.join("one/a.md"), "# A\n\n[other](../two/b.md#b) [self](a.md#a) [local](#a) [outside](https://example.com/doc.md#b)\n").unwrap();
    fs::write(directory.join("two/b.md"), "# B\n").unwrap();
    fs::write(directory.join("a.md"), "# Root\n").unwrap();
    for format in ["markdown", "markdown+rebase_relative_paths"] {
        let output = run_in(
            &directory,
            &[
                "-f",
                format,
                "-t",
                "html",
                "--file-scope",
                "--wrap=none",
                "a.md",
                "one/a.md",
                "two/b.md",
            ],
            "",
        );
        assert!(output.success, "{}", output.stderr);
        for target in [
            "#two__b.md__b",
            "#one__a.md__a",
            "https://example.com/doc.md#b",
        ] {
            assert!(
                output.stdout.contains(&format!("href=\"{target}\"")),
                "{format}: {}",
                output.stdout
            );
        }
        assert_eq!(output.stdout.matches("href=\"#one__a.md__a\"").count(), 2);
    }
}

#[cfg(feature = "standalone")]
#[test]
fn json_variables_keep_types_and_follow_argument_order() {
    let directory = input_directory("typed-template-variables");
    fs::write(
        directory.join("view.tpl"),
        "$if(flag)$yes$else$no$endif$|$object.name$|$for(value)$$value$$sep$,$endfor$",
    )
    .unwrap();
    let cases = [
        (
            vec![
                "--variable-json",
                "flag:false",
                "--variable-json",
                "object:{\"name\":\"ok\"}",
                "--variable-json",
                "value:[1,2]",
            ],
            "no|ok|1,2",
        ),
        (
            vec![
                "-V",
                "value:first",
                "--variable-json",
                "value:[2,3]",
                "-V",
                "value:last",
            ],
            "no||2,3,last",
        ),
        (
            vec![
                "--variable-json",
                "value:[1,2]",
                "--variable-json",
                "value:[3,4]",
            ],
            "no||3,4",
        ),
        (vec!["-V", "flag:false"], "yes||"),
        (vec!["--variable-json", "value:null"], "no||"),
    ];
    for (variables, expected) in cases {
        let mut arguments = vec!["-t", "plain", "--template", "view.tpl"];
        arguments.extend(variables);
        let output = run_in(&directory, &arguments, "");
        assert!(output.success, "{}", output.stderr);
        assert_eq!(output.stdout, expected);
    }
    let output = run(&["--variable-json", "value:{bad}"], "");
    assert!(!output.success);
    assert!(output.stderr.contains("invalid JSON for variable 'value'"));
}

#[test]
fn later_options_replace_values_and_disable_boolean_flags() {
    let input = "# Title\n\nText\n";
    for arguments in [
        vec!["-s", "--standalone=false", "-t", "html"],
        vec!["-N", "--number-sections=false", "-t", "html"],
        vec!["--toc", "--toc=false", "-t", "html"],
    ] {
        let output = run(&arguments, input);
        assert!(output.success, "{}", output.stderr);
        assert_eq!(output.stdout, "<h1 id=\"title\">Title</h1>\n<p>Text</p>\n");
    }
    let output = run(
        &["-t", "html", "-t", "plain", "--wrap=auto", "--wrap=none"],
        input,
    );
    assert!(output.success, "{}", output.stderr);
    assert_eq!(output.stdout, "Title\n\nText\n");
    let output = run(&["--standalone=invalid"], input);
    assert!(!output.success);
    assert!(output.stderr.contains("invalid value 'invalid'"));
}

#[test]
fn defaults_keep_typed_literal_metadata_and_input_order() {
    let directory = input_directory("defaults-metadata");
    fs::create_dir_all(directory.join("settings")).unwrap();
    fs::write(directory.join("first.md"), "first").unwrap();
    fs::write(directory.join("second.md"), "second").unwrap();
    fs::write(directory.join("last.md"), "last").unwrap();
    fs::write(
        directory.join("settings/base.yaml"),
        "input-files: [\"${.}/../first.md\"]\nmetadata: {title: base}\n",
    )
    .unwrap();
    fs::write(directory.join("settings/child.yaml"), "defaults: \"${.}/base\"\nreader: markdown\nwriter: json\ninput-files: [\n  \"${.}/../second.md\"\n]\nmetadata:\n  title: '*literal*'\n  first: &shared\n    enabled: false\n    items: [one, two]\n  second: *shared\n  quoted: 'true'\n  empty: null\n  number: 1.234567890123456789\n  block: |\n    one\n    two\n").unwrap();
    let output = run_in(
        &directory,
        &[
            "-M",
            "title:before",
            "last.md",
            "-d",
            "settings/child",
            "-M",
            "title:after",
        ],
        "",
    );
    assert!(output.success, "{}", output.stderr);
    let document: serde_json::Value = serde_json::from_str(&output.stdout).unwrap();
    assert_eq!(
        document["meta"]["title"],
        serde_json::json!({"t":"MetaList","c":[{"t":"MetaString","c":"*literal*"},{"t":"MetaString","c":"after"}]})
    );
    assert_eq!(document["meta"]["first"], document["meta"]["second"]);
    assert_eq!(document["meta"]["first"]["c"]["enabled"]["c"], false);
    assert_eq!(document["meta"]["quoted"]["c"], "true");
    assert_eq!(document["meta"]["empty"]["c"], "");
    assert_eq!(document["meta"]["number"]["c"], "1.234567890123456789");
    assert_eq!(document["meta"]["block"]["c"], "one\ntwo\n");
    let paragraphs: Vec<_> = document["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|block| block["c"][0]["c"].as_str().unwrap())
        .collect();
    assert_eq!(paragraphs, ["first", "second", "last"]);
}

#[test]
fn defaults_variables_and_cli_values_follow_source_order() {
    let directory = input_directory("defaults-variables");
    fs::write(
        directory.join("view.tpl"),
        "$if(flag)$yes$else$no$endif$|$object.name$|$for(value)$$value$$sep$,$endfor$",
    )
    .unwrap();
    fs::write(directory.join("settings.yaml"), "to: plain\ntemplate: '${.}/view.tpl'\nvariables: {flag: false, object: {name: ok}, value: [2, 3]}\n").unwrap();
    for (arguments, expected) in [
        (
            vec!["-V", "value:before", "-dsettings", "-V", "value:after"],
            "no|ok|2,3,after",
        ),
        (
            vec!["--defaults=settings", "--variable-json", "value:[4,5]"],
            "no|ok|4,5",
        ),
        (vec!["-sd=settings", "-Vflag:true"], "yes|ok|2,3"),
    ] {
        let output = run_in(&directory, &arguments, "");
        assert!(output.success, "{}", output.stderr);
        assert_eq!(output.stdout, expected);
    }
}

#[test]
fn defaults_search_files_and_reject_invalid_configuration() {
    let directory = input_directory("defaults-validation");
    fs::create_dir_all(directory.join("data/defaults")).unwrap();
    fs::write(
        directory.join("data/defaults/found.yaml"),
        "to: html\nstandalone: false\n",
    )
    .unwrap();
    fs::write(
        directory.join("with-data.yaml"),
        "data-dir: data\ndefaults: found\n",
    )
    .unwrap();
    for arguments in [
        vec!["-s", "--data-dir=data", "-d", "found"],
        vec!["-s", "-dwith-data"],
    ] {
        let output = run_in(&directory, &arguments, "# Title");
        assert!(output.success, "{}", output.stderr);
        assert_eq!(output.stdout, "<h1 id=\"title\">Title</h1>\n");
    }
    for (source, error) in [
        ("defaults: bad\n", "circular defaults file reference"),
        ("unknown-option: true\n", "unknown option 'unknown-option'"),
        ("standalone: 'false'\n", "expected a boolean"),
        ("input-files: [missing\n", "invalid defaults file"),
        ("- item\n", "must contain a mapping"),
    ] {
        fs::write(directory.join("bad.yaml"), source).unwrap();
        let output = run_in(&directory, &["-dbad"], "");
        assert!(!output.success, "{source}");
        assert_eq!(
            output.code,
            Some(if source.starts_with("defaults:") {
                63
            } else {
                64
            })
        );
        assert!(output.stderr.contains(error), "{}", output.stderr);
    }
    let missing = run_in(&directory, &["-dmissing"], "");
    assert_eq!(missing.code, Some(1));
    fs::write(directory.join("--defaults"), "literal file").unwrap();
    let output = run_in(&directory, &["-tplain", "--", "--defaults"], "");
    assert!(output.success, "{}", output.stderr);
    assert_eq!(output.stdout, "literal file\n");
    let output = run_in(
        &directory,
        &["--pdf-engine-opt", "-dmissing", "-tplain"],
        "text",
    );
    assert_eq!(output.code, Some(2));
    assert!(output.stderr.contains("--pdf-engine-opt"));
    assert!(!output.stderr.contains("defaults file"));
}

#[test]
fn later_math_methods_replace_earlier_methods() {
    for (flags, expected, absent) in [
        (
            vec![
                "--mathjax=https://test.invalid/jax",
                "--katex=https://test.invalid/katex",
            ],
            "https://test.invalid/katex",
            "https://test.invalid/jax",
        ),
        (
            vec![
                "--katex=https://test.invalid/katex",
                "--mathjax=https://test.invalid/jax",
            ],
            "https://test.invalid/jax",
            "https://test.invalid/katex",
        ),
    ] {
        let mut arguments = vec!["-s", "-t", "html"];
        arguments.extend(flags);
        let output = run(&arguments, "$x$");
        assert!(output.success, "{}", output.stderr);
        assert!(output.stdout.contains(expected));
        assert!(!output.stdout.contains(absent));
    }
}

#[test]
fn resource_path_uses_the_last_cli_or_defaults_value() {
    let directory = input_directory("resource-path-order");
    for name in ["first", "second"] {
        fs::create_dir_all(directory.join(name)).unwrap();
        fs::write(directory.join(name).join("image.png"), name).unwrap();
    }
    fs::write(directory.join("settings.yaml"), "resource-path: [second]\n").unwrap();
    for (flags, expected, absent) in [
        (
            vec!["--resource-path=first", "--resource-path=second"],
            "c2Vjb25k",
            "Zmlyc3Q=",
        ),
        (
            vec!["--resource-path=first", "-dsettings"],
            "c2Vjb25k",
            "Zmlyc3Q=",
        ),
        (
            vec!["-dsettings", "--resource-path=first"],
            "Zmlyc3Q=",
            "c2Vjb25k",
        ),
    ] {
        let mut arguments = vec!["-thtml", "--embed-resources"];
        arguments.extend(flags);
        let output = run_in(&directory, &arguments, "![x](image.png)");
        assert!(output.success, "{}", output.stderr);
        assert!(output.stdout.contains(expected), "{}", output.stdout);
        assert!(!output.stdout.contains(absent), "{}", output.stdout);
    }
}

#[test]
fn json_template_numbers_keep_precision_and_use_numeric_notation() {
    let directory = input_directory("json-template-numbers");
    fs::write(directory.join("number.tpl"), "$value$").unwrap();
    for (number, expected) in [
        ("2.0", "2"),
        ("1e3", "1000"),
        ("1e20", "100000000000000000000"),
        ("0.0123", "1.23e-2"),
        ("-0.0", "0"),
        ("1.234567890123456789", "1.234567890123456789"),
        (
            "123456789012345678901234567890",
            "123456789012345678901234567890",
        ),
        ("1e1000000000", "1.0e1000000000"),
    ] {
        let variable = format!("value:{number}");
        let output = run_in(
            &directory,
            &[
                "-thtml",
                "--template=number.tpl",
                "--variable-json",
                &variable,
            ],
            "",
        );
        assert!(output.success, "{}", output.stderr);
        assert_eq!(output.stdout, expected);
    }
}

#[test]
fn unused_defaults_variables_can_contain_cli_separators() {
    let directory = input_directory("defaults-variable-names");
    fs::write(
        directory.join("options.yaml"),
        "to: plain\nvariables: {\"a:b\": first, \"a=b\": second}\n",
    )
    .unwrap();
    let output = run_in(&directory, &["-doptions"], "body");
    assert!(output.success, "{}", output.stderr);
    assert_eq!(output.stdout, "body\n");
}

#[test]
#[cfg(all(feature = "read-asciidoc", feature = "write-json"))]
fn asciidoc_preserve_tabs_reaches_the_reader() {
    for (flags, expected) in [
        (&[][..], "    code"),
        (&["--tab-stop=8"][..], "        code"),
        (&["--preserve-tabs", "--tab-stop=8"][..], "\tcode"),
        (&["--tab-stop=8", "--preserve-tabs"][..], "\tcode"),
        (&["-pTRUE"][..], "\tcode"),
        (&["-pfalse"][..], "    code"),
    ] {
        let mut arguments = vec!["-f", "asciidoc", "-t", "json"];
        arguments.extend(flags);
        let result = run(&arguments, "----\n\tcode\n----\n");
        assert!(result.success, "{flags:?}: {}", result.stderr);
        let document: serde_json::Value = serde_json::from_str(&result.stdout).unwrap();
        assert_eq!(document["blocks"][0]["c"][1], expected, "{flags:?}");
    }
}

#[test]
#[cfg(all(feature = "read-asciidoc", feature = "write-json"))]
fn asciidoc_file_scope_preserves_cross_file_targets() {
    let directory = input_directory("asciidoc-file-scope");
    fs::write(
        directory.join("first.adoc"),
        "== Same\n\nxref:_same[local] link:second.adoc#_same[cross]\n",
    )
    .unwrap();
    fs::write(directory.join("second.adoc"), "== Same\n").unwrap();
    let result = run_in(
        &directory,
        &["--file-scope", "-t", "json", "first.adoc", "second.adoc"],
        "",
    );
    assert!(result.success, "{}", result.stderr);
    let document: serde_json::Value = serde_json::from_str(&result.stdout).unwrap();
    let blocks = &document["blocks"];
    assert_eq!(blocks[0]["c"][1][0], "first.adoc___same");
    assert_eq!(blocks[1]["c"][0]["c"][2][0], "#first.adoc___same");
    assert_eq!(blocks[1]["c"][2]["c"][2][0], "second.adoc#_same");
    assert_eq!(blocks[2]["c"][1][0], "second.adoc___same");
}

/// A format, its file extension, the line that includes the file `NAME`, and whether the name
/// resolves beside the including file (otherwise against the working directory).
#[cfg(feature = "full")]
const INCLUDES: &[(&str, &str, &str, bool)] = &[
    ("org", "org", "#+INCLUDE: \"NAME\"", true),
    ("rst", "rst", ".. include:: NAME", true),
    ("man", "man", ".so NAME", false),
    ("latex", "tex", "\\input{NAME}", false),
    ("typst", "typ", "#include \"NAME\"", true),
];

#[cfg(feature = "full")]
#[test]
fn each_input_file_resolves_and_guards_its_own_includes() {
    let directory = input_directory("input-includes");
    for &(format, extension, include, beside) in INCLUDES {
        let convert = |inputs: [&str; 2]| {
            let mut command = Command::new(env!("CARGO_BIN_EXE_carta"));
            command.args(["-f", format, "-t", "plain"]).args(inputs);
            command.current_dir(&directory).env_remove("TEXINPUTS");
            let result = run_command(&mut command, b"");
            assert!(result.success, "{format}: {}", result.stderr);
            result.stdout
        };
        let name = |stem: &str| format!("{stem}.{extension}");
        let including = |file: &str| format!("Text.\n\n{}\n", include.replace("NAME", file));
        fs::write(directory.join(name("first")), including(&name("second"))).unwrap();
        fs::write(directory.join(name("second")), "Second.\n").unwrap();
        let output = convert([&name("first"), &name("second")]);
        assert_eq!(output.matches("Second.").count(), 2, "{format}: {output}");

        if beside {
            for folder in ["a", "b"] {
                fs::create_dir_all(directory.join(folder)).unwrap();
                let file = |stem: &str| directory.join(folder).join(name(stem));
                fs::write(file("main"), including(&name("part"))).unwrap();
                fs::write(file("part"), format!("Part {folder}.\n")).unwrap();
            }
            let output = convert([
                &format!("a/{}", name("main")),
                &format!("b/{}", name("main")),
            ]);
            assert!(
                output.contains("Part a.") && output.contains("Part b."),
                "{format}: {output}"
            );
        }
    }
}
