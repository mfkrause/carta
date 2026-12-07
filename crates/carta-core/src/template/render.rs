//! Render a [`Template`] against a [`Value`] context.
//!
//! An ASCII-space-only line prefix indents multiline values; other prefixes do not.
//! Literal text stays verbatim. [`FLUSH_LINE`] removes its mark and leading indentation.
//! [`Value::Blocks`] lay out against the template text around them as their layout says.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use super::node::{Expr, Node, Template};
use super::pipe;
use super::{TemplateError, Value};
use crate::{BodyEnding, BodyOpening, FLUSH_LINE};

/// Guards against unbounded partial recursion (a partial that includes itself).
const MAX_DEPTH: usize = 64;

/// A loop binding: the current element, and the bare name it is reachable under (besides `$it$`).
/// The element borrows into the root context whenever the iterated value did, so a loop over a
/// context list never copies its elements.
struct Scope<'a> {
    bind: Option<String>,
    value: Cow<'a, Value>,
}

/// A parsed-partial cache layered over the caller's name→source resolver. A partial referenced more
/// than once (across the template or from inside a loop body) is read and parsed a single time,
/// and later references reuse the parsed tree. A name that resolves to no source is remembered as
/// absent.
struct Partials<'a> {
    resolve: &'a dyn Fn(&str) -> Option<String>,
    cache: RefCell<BTreeMap<String, Option<Rc<Template>>>>,
}

impl<'a> Partials<'a> {
    fn new(resolve: &'a dyn Fn(&str) -> Option<String>) -> Self {
        Self {
            resolve,
            cache: RefCell::new(BTreeMap::new()),
        }
    }

    /// The parsed partial named `name`, or `None` when no source resolves for it. The parsed tree is
    /// cached so repeated references parse the source once; a parse error in the source propagates.
    fn get(&self, name: &str) -> Result<Option<Rc<Template>>, TemplateError> {
        if let Some(cached) = self.cache.borrow().get(name) {
            return Ok(cached.clone());
        }
        let parsed = match (self.resolve)(name) {
            // Strip one trailing newline so the line a `$name()$` sits on is not forced open.
            Some(source) => Some(Rc::new(Template::parse(
                source.strip_suffix('\n').unwrap_or(&source),
            )?)),
            None => None,
        };
        self.cache
            .borrow_mut()
            .insert(name.to_owned(), parsed.clone());
        Ok(parsed)
    }
}

/// Rendered output with trailing-value newline absorption.
///
/// A value ending in a newline consumes immediately following template newlines.
/// Literal text does not enable absorption, so authored blank lines between literals remain.
#[derive(Default)]
struct Sink {
    buf: String,
    absorb: Absorb,
    /// Whether a blank line is owed before the next text; line ends meanwhile vanish into it.
    pending: bool,
}

/// Which template newlines after a value ending in a newline vanish.
#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Absorb {
    #[default]
    None,
    /// Only the first: the value was indented under a space-only prefix.
    One,
    /// Every one up to the next text.
    All,
}

impl Sink {
    /// Append an interpolated value as its form and layout say.
    fn push(&mut self, value: &Value) {
        match value {
            Value::Blocks { text, layout } => self.push_blocks(text, layout),
            other if pipe::ends_own_line(other) => self.push_line_ended(&pipe::stringify(other)),
            other => self.push_value(&pipe::stringify(other)),
        }
    }

    /// Append literal template text verbatim, save that a preceding value's trailing newline first
    /// swallows leading newlines of this text.
    fn push_literal(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let text = self.take_absorbed(text);
        let text = self.take_pending(text);
        if text.is_empty() {
            return;
        }
        self.buf.push_str(text);
        self.absorb = Absorb::None;
    }

    /// Append an interpolated value, indenting its continuation lines to a space-only current-line
    /// prefix. A preceding value's trailing newline swallows leading newlines of this value; a
    /// value that ends in a newline arms the same rule for whatever follows. A value of newlines
    /// alone (an empty block) adds the line ends the output lacks for one blank line, and none at
    /// its start.
    fn push_value(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let text = self.take_absorbed(text);
        let text = self.take_pending(text);
        if text.is_empty() {
            return;
        }
        if text.bytes().all(|byte| byte == b'\n') {
            let present = self
                .buf
                .len()
                .saturating_sub(self.buf.trim_end_matches('\n').len());
            // Several blank lines (a list of blank values, say) show as one.
            if !self.buf.is_empty() {
                self.buf
                    .push_str(&"\n".repeat(text.len().min(2).saturating_sub(present)));
            }
            self.absorb = Absorb::All;
            return;
        }
        let indent = self.current_indent();
        let pad = " ".repeat(indent);
        // A value opening with a line end before a marked line ends only a line that holds text.
        let mut drop_line_end = text
            .strip_prefix('\n')
            .is_some_and(|rest| rest.starts_with(FLUSH_LINE))
            && (self.buf.is_empty() || self.buf.ends_with('\n'));
        let mut lines = text.split('\n');
        if let Some(first) = lines.next() {
            self.push_value_line(first, "");
        }
        for line in lines {
            if !std::mem::take(&mut drop_line_end) {
                self.buf.push('\n');
            }
            // Prefix only content lines; indenting a blank one would leave trailing spaces.
            if !line.is_empty() {
                self.push_value_line(line, &pad);
            }
        }
        self.absorb = match (text.ends_with('\n'), indent) {
            (false, _) => Absorb::None,
            (true, 0) => Absorb::All,
            (true, _) => Absorb::One,
        };
    }

    /// Append one line of an interpolated value under `pad`, or at column zero when the line marks
    /// itself for it.
    fn push_value_line(&mut self, line: &str, pad: &str) {
        match line.split_once(FLUSH_LINE) {
            Some((leading, rest)) if leading.bytes().all(|byte| byte == b' ') => {
                self.buf.push_str(rest);
            }
            _ => {
                self.buf.push_str(pad);
                self.buf.push_str(line);
            }
        }
    }

    /// Drop the leading newlines of `text` that a preceding value armed absorption for; a single
    /// absorbed newline disarms the rule once text arrives.
    fn take_absorbed<'a>(&mut self, text: &'a str) -> &'a str {
        match self.absorb {
            Absorb::None => text,
            Absorb::One => {
                self.absorb = Absorb::None;
                text.strip_prefix('\n').unwrap_or(text)
            }
            Absorb::All => text.trim_start_matches('\n'),
        }
    }

    /// Append rendered blocks after the blank lines they open with, ending them as `layout` says.
    fn push_blocks(&mut self, text: &str, layout: &BodyOpening) {
        if let Some(marks) = &layout.marked_line
            && self.shows_text()
        {
            self.end_line(1);
            if !self.buf.ends_with("\n\n") {
                self.buf.push_str(marks);
                self.buf.push('\n');
            }
        }
        if layout.gap {
            if self.buf.ends_with('\n') {
                self.buf.pop();
            }
            self.pending = true;
        }
        // Past the second, an empty line finds its blank line already shown.
        for _ in 0..layout.empty_lines.min(2) {
            self.settle();
            self.pending = true;
        }
        if layout.hard_lines > 0 {
            self.settle();
            self.buf.push_str(&"\n".repeat(layout.hard_lines));
            self.absorb = Absorb::None;
            // The text's own copies of these line ends vanish into the blank line after them.
            self.pending = true;
        }
        let content = text.trim_end_matches('\n');
        match layout.ending {
            BodyEnding::Blank => self.push_value(text),
            BodyEnding::Line => self.push_line_ended(text),
            BodyEnding::Soft => {
                if !content.is_empty() {
                    self.push_value(&format!("{content}\n\n"));
                }
                self.pending = true;
            }
            BodyEnding::Break => {
                self.push_value(content);
                // An empty body leaves a value's line ends before it absorbing the template's.
                if !self.buf.is_empty() && !self.buf.ends_with('\n') {
                    self.buf.push('\n');
                    self.absorb = Absorb::None;
                }
            }
        }
    }

    /// Append a value ending in a line end of its own, which absorbs no template line ends after it.
    fn push_line_ended(&mut self, text: &str) {
        // Line ends alone still show the blank line pending before them.
        if text.bytes().all(|byte| byte == b'\n') {
            self.settle();
        }
        self.push_value(text);
        self.absorb = Absorb::None;
    }

    /// Drop the leading newlines of `text` while a blank line is pending, showing it once text
    /// remains.
    fn take_pending<'a>(&mut self, text: &'a str) -> &'a str {
        if !self.pending {
            return text;
        }
        let text = text.trim_start_matches('\n');
        if !text.is_empty() {
            self.settle();
        }
        text
    }

    /// Show the pending blank line, which separates only when text came before it.
    fn settle(&mut self) {
        if std::mem::take(&mut self.pending) && self.shows_text() {
            self.end_line(2);
        }
    }

    /// End the output with `count` line ends at least, dropping the spaces the last line ends with.
    fn end_line(&mut self, count: usize) {
        self.buf.truncate(self.buf.trim_end_matches(' ').len());
        let present = self
            .buf
            .len()
            .saturating_sub(self.buf.trim_end_matches('\n').len());
        for _ in present..count {
            self.buf.push('\n');
        }
    }

    /// Whether the output holds anything besides line ends.
    fn shows_text(&self) -> bool {
        self.buf.bytes().any(|byte| byte != b'\n')
    }

    /// The indentation to apply to a value's continuation lines: the current line's width when it is
    /// all spaces, else zero.
    fn current_indent(&self) -> usize {
        let line = match self.buf.rfind('\n') {
            Some(k) => self.buf.get(k + 1..).unwrap_or(""),
            None => self.buf.as_str(),
        };
        if !line.is_empty() && line.bytes().all(|b| b == b' ') {
            line.len()
        } else {
            0
        }
    }
}

impl Template {
    /// Render the template against `context`. `resolve_partial` maps a partial name to its source
    /// text; pass a closure returning `None` for templates that use no partials.
    ///
    /// # Errors
    /// [`TemplateError`] when a referenced partial cannot be resolved (`resolve_partial` returns
    /// `None` for a name the template actually uses).
    pub fn render(
        &self,
        context: &Value,
        resolve_partial: &dyn Fn(&str) -> Option<String>,
    ) -> Result<String, TemplateError> {
        let partials = Partials::new(resolve_partial);
        let mut sink = Sink::default();
        let mut scopes = Vec::new();
        render_nodes(&self.nodes, context, &mut scopes, &partials, 0, &mut sink)?;
        Ok(sink.buf)
    }

    /// Render the template as a standalone document. A final empty line is dropped, so a template
    /// whose last line interpolates nothing ends early; a blank line still pending at the end only
    /// ends the last line.
    ///
    /// # Errors
    /// As [`Template::render`].
    pub fn render_document(
        &self,
        context: &Value,
        resolve_partial: &dyn Fn(&str) -> Option<String>,
    ) -> Result<String, TemplateError> {
        let partials = Partials::new(resolve_partial);
        let mut sink = Sink::default();
        let mut scopes = Vec::new();
        render_nodes(&self.nodes, context, &mut scopes, &partials, 0, &mut sink)?;
        if sink.pending {
            if sink.shows_text() {
                sink.end_line(1);
            }
        } else if sink.buf == "\n" || sink.buf.ends_with("\n\n") {
            sink.buf.pop();
        }
        Ok(sink.buf)
    }
}

fn render_nodes<'a>(
    nodes: &[Node],
    ctx: &'a Value,
    scopes: &mut Vec<Scope<'a>>,
    partials: &Partials<'_>,
    depth: usize,
    out: &mut Sink,
) -> Result<(), TemplateError> {
    for node in nodes {
        render_node(node, ctx, scopes, partials, depth, out)?;
    }
    Ok(())
}

fn render_node<'a>(
    node: &Node,
    ctx: &'a Value,
    scopes: &mut Vec<Scope<'a>>,
    partials: &Partials<'_>,
    depth: usize,
    out: &mut Sink,
) -> Result<(), TemplateError> {
    match node {
        Node::Literal(text) => out.push_literal(text),
        Node::Var(expr) => {
            if let Some(value) = eval(expr, ctx, scopes) {
                out.push(&value);
            } else if !expr.pipes.is_empty() {
                // An absent path is an empty value whose pipes still apply: `$x/length$` gives `0`.
                let mut value = Value::Str(String::new());
                for filter in &expr.pipes {
                    value = pipe::apply(&value, filter);
                }
                out.push_value(&pipe::stringify(&value));
            }
        }
        Node::If {
            branches,
            otherwise,
        } => {
            for (cond, body) in branches {
                if eval(cond, ctx, scopes)
                    .as_deref()
                    .is_some_and(Value::is_truthy)
                {
                    return render_nodes(body, ctx, scopes, partials, depth, out);
                }
            }
            render_nodes(otherwise, ctx, scopes, partials, depth, out)?;
        }
        Node::For {
            expr,
            bind,
            body,
            sep,
        } => render_for(
            expr,
            bind.as_ref(),
            body,
            sep,
            ctx,
            scopes,
            partials,
            depth,
            out,
        )?,
        Node::Partial {
            name,
            map_over,
            sep,
        } => render_partial(
            name,
            map_over.as_ref(),
            sep.as_ref(),
            ctx,
            scopes,
            partials,
            depth,
            out,
        )?,
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn render_for<'a>(
    expr: &Expr,
    bind: Option<&String>,
    body: &[Node],
    sep: &[Node],
    ctx: &'a Value,
    scopes: &mut Vec<Scope<'a>>,
    partials: &Partials<'_>,
    depth: usize,
    out: &mut Sink,
) -> Result<(), TemplateError> {
    let Some(items) = eval_items(expr, ctx, scopes).map(into_items) else {
        return Ok(());
    };
    for (i, item) in items.into_iter().enumerate() {
        if i > 0 {
            render_nodes(sep, ctx, scopes, partials, depth, out)?;
        }
        scopes.push(Scope {
            bind: bind.cloned(),
            value: item,
        });
        let result = render_nodes(body, ctx, scopes, partials, depth, out);
        scopes.pop();
        result?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn render_partial<'a>(
    name: &str,
    map_over: Option<&Expr>,
    sep: Option<&String>,
    ctx: &'a Value,
    scopes: &mut Vec<Scope<'a>>,
    partials: &Partials<'_>,
    depth: usize,
    out: &mut Sink,
) -> Result<(), TemplateError> {
    if depth >= MAX_DEPTH {
        return Ok(());
    }
    let Some(template) = partials.get(name)? else {
        return Err(TemplateError::new(format!(
            "partial `{name}` could not be found"
        )));
    };
    match map_over {
        None => {
            let rendered = render_to_string(&template.nodes, ctx, scopes, partials, depth + 1)?;
            out.push_value(&rendered);
        }
        Some(expr) => {
            let Some(items) = eval_items(expr, ctx, scopes).map(into_items) else {
                return Ok(());
            };
            let separator = sep.cloned().unwrap_or_default();
            let mut pieces = Vec::new();
            for item in items {
                scopes.push(Scope {
                    bind: None,
                    value: item,
                });
                let result = render_to_string(&template.nodes, ctx, scopes, partials, depth + 1);
                scopes.pop();
                pieces.push(result?);
            }
            out.push_value(&pieces.join(&separator));
        }
    }
    Ok(())
}

/// Render `nodes` into an independent string, used for a partial's body before it is interpolated as
/// a single value into the surrounding output.
fn render_to_string<'a>(
    nodes: &[Node],
    ctx: &'a Value,
    scopes: &mut Vec<Scope<'a>>,
    partials: &Partials<'_>,
    depth: usize,
) -> Result<String, TemplateError> {
    let mut sink = Sink::default();
    render_nodes(nodes, ctx, scopes, partials, depth, &mut sink)?;
    Ok(sink.buf)
}

/// A scalar or map iterates as a single element; a list iterates its elements, by reference when
/// the list itself was borrowed, so its elements are not copied into their loop scopes.
fn into_items(value: Cow<'_, Value>) -> Vec<Cow<'_, Value>> {
    match value {
        Cow::Borrowed(Value::List(items)) => items.iter().map(Cow::Borrowed).collect(),
        Cow::Borrowed(other) => vec![Cow::Borrowed(other)],
        Cow::Owned(Value::List(items)) => items.into_iter().map(Cow::Owned).collect(),
        Cow::Owned(other) => vec![Cow::Owned(other)],
    }
}

/// Resolve an expression to a value, applying its pipes. `None` means the path is absent.
fn eval<'a>(expr: &Expr, ctx: &'a Value, scopes: &'a [Scope<'_>]) -> Option<Cow<'a, Value>> {
    let base = lookup(&expr.path, ctx, scopes)?;
    if expr.pipes.is_empty() {
        return Some(Cow::Borrowed(base));
    }
    let mut value = Cow::Borrowed(base);
    for filter in &expr.pipes {
        value = Cow::Owned(pipe::apply(value.as_ref(), filter));
    }
    Some(value)
}

/// Resolve an expression for iteration. Unlike [`eval`], the returned borrow is independent of the
/// scope stack, so per-element loop scopes can be pushed while the elements stay borrowed: a
/// pipe-free path whose chain stays within borrowed values borrows straight into the root context,
/// and a chain passing through an owned loop element clones its result instead.
fn eval_items<'a>(expr: &Expr, ctx: &'a Value, scopes: &[Scope<'a>]) -> Option<Cow<'a, Value>> {
    let mut value = lookup_long(&expr.path, ctx, scopes)?;
    for filter in &expr.pipes {
        value = Cow::Owned(pipe::apply(value.as_ref(), filter));
    }
    Some(value)
}

/// Walk a dotted path. The head segment resolves against loop scopes (`it`, then bound names) before
/// the root context; the rest descends through maps.
fn lookup<'a>(path: &[String], ctx: &'a Value, scopes: &'a [Scope<'_>]) -> Option<&'a Value> {
    let (head, rest) = path.split_first()?;
    let base = if head == "it"
        && let Some(scope) = scopes.last()
    {
        scope.value.as_ref()
    } else if let Some(scope) = scopes
        .iter()
        .rev()
        .find(|s| s.bind.as_deref() == Some(head.as_str()))
    {
        scope.value.as_ref()
    } else if let Value::Map(map) = ctx {
        map.get(head)?
    } else {
        return None;
    };
    descend(base, rest)
}

/// Walk a dotted path like [`lookup`], but return a value whose borrow outlives the scope stack.
fn lookup_long<'a>(
    path: &[String],
    ctx: &'a Value,
    scopes: &[Scope<'a>],
) -> Option<Cow<'a, Value>> {
    let (head, rest) = path.split_first()?;
    let scope_base = if head == "it"
        && let Some(scope) = scopes.last()
    {
        Some(&scope.value)
    } else {
        scopes
            .iter()
            .rev()
            .find(|s| s.bind.as_deref() == Some(head.as_str()))
            .map(|scope| &scope.value)
    };
    match scope_base {
        Some(Cow::Borrowed(base)) => descend(base, rest).map(Cow::Borrowed),
        Some(Cow::Owned(base)) => descend(base, rest).map(|found| Cow::Owned(found.clone())),
        None => match ctx {
            Value::Map(map) => descend(map.get(head)?, rest).map(Cow::Borrowed),
            _ => None,
        },
    }
}

/// Descend through nested maps, one path segment at a time.
fn descend<'v>(mut current: &'v Value, rest: &[String]) -> Option<&'v Value> {
    for segment in rest {
        match current {
            Value::Map(map) => current = map.get(segment)?,
            _ => return None,
        }
    }
    Some(current)
}
