//! Rules of markdown-it 14 where the `markdown-it` crate reads something else.

use std::collections::HashMap;
use std::marker::PhantomData;
use std::sync::OnceLock;

use markdown_it::generics::inline::emph_pair::EmphMarker;
use markdown_it::generics::inline::full_link::LinkPrefixScanner;
use markdown_it::parser::block::{BlockRule, BlockState};
use markdown_it::parser::extset::{NodeExt, RootExt};
use markdown_it::parser::inline::{InlineRoot, InlineRule, InlineState, TextSpecial};
use markdown_it::plugins::cmark::block::blockquote::{Blockquote, BlockquoteScanner};
use markdown_it::plugins::cmark::block::code::{CodeBlock, CodeScanner};
use markdown_it::plugins::cmark::block::fence::{CodeFence, FenceScanner};
use markdown_it::plugins::cmark::block::lheading::{LHeadingScanner, SetextHeader};
use markdown_it::plugins::cmark::block::list::{BulletList, OrderedList};
use markdown_it::plugins::cmark::block::paragraph::ParagraphScanner;
use markdown_it::plugins::cmark::inline::emphasis::{Em, Strong};
use markdown_it::plugins::extra::strikethrough::Strikethrough;
use markdown_it::plugins::extra::tables::{self, ColumnAlignment, TableBody, TableCell, TableHead, TableRow};
use markdown_it::{MarkdownIt, Node};
use regex::Regex;

pub(super) fn add(parser: &mut MarkdownIt) {
    let block = &mut parser.block;
    block.remove_rule::<BlockquoteScanner>();
    block.add_rule::<Quote>().alias::<BlockquoteScanner>();
    block.add_rule::<ListAfter>().before::<BlockquoteScanner>();
    block.remove_rule::<CodeScanner>();
    block.add_rule::<Reread<CodeScanner>>().alias::<CodeScanner>();
    block.remove_rule::<FenceScanner>();
    block.add_rule::<Reread<FenceScanner>>().alias::<FenceScanner>();
    block.remove_rule::<LHeadingScanner>();
    block.add_rule::<Reread<LHeadingScanner>>().alias::<LHeadingScanner>().before::<ParagraphScanner>().after_all();
    block.remove_rule::<ParagraphScanner>();
    block.add_rule::<Reread<ParagraphScanner>>().alias::<ParagraphScanner>().after_all();
    let inline = &mut parser.inline;
    inline.remove_rule::<LinkPrefixScanner<'!', true>>();
    inline.add_rule::<Image>().alias::<LinkPrefixScanner<'!', true>>();
    inline.add_rule::<LoneBackslash>().before_all();
    inline.add_rule::<Pair<'*'>>().before_all();
    inline.add_rule::<Pair<'_'>>().before_all();
}

/// Where a line inside a quote starts, after `>` and its space, and the columns that markdown-it
/// counts before it: those since the quote around, not since the start of the line.
#[derive(Debug, Default)]
struct LineStarts(HashMap<usize, (usize, i32)>);

impl RootExt for LineStarts {}

fn line_start(state: &BlockState, line: usize) -> (usize, i32) {
    let starts = state.root_ext.get::<LineStarts>();
    starts.and_then(|starts| starts.0.get(&line).copied()).unwrap_or((state.line_offsets[line].line_start, 0))
}

fn set_line_start(state: &mut BlockState, line: usize, start: Option<(usize, i32)>) {
    let starts = &mut state.root_ext.get_or_insert_default::<LineStarts>().0;
    match start {
        Some(start) => starts.insert(line, start),
        None => starts.remove(&line),
    };
}

/// The lines without `indent` columns, and where each one is in the source.
fn lines(state: &BlockState, from: usize, to: usize, indent: i32, last_newline: bool) -> (String, Vec<(usize, usize)>) {
    let mut text = String::new();
    let mut mapping = Vec::new();
    for line in from..to {
        let offsets = &state.line_offsets[line];
        let (mut start, before) = line_start(state, line);
        let mut column = 0;
        while start < offsets.line_end && column < indent {
            column += match state.src.as_bytes()[start] {
                b'\t' => 4 - (column + before) % 4,
                b' ' => 1,
                // The marker of a list.
                _ if start < offsets.first_nonspace => 1,
                _ => break,
            };
            start += 1;
        }
        mapping.push((text.len(), start));
        text.extend((indent..column).map(|_| ' '));
        text.push_str(&state.src[start..offsets.line_end]);
        if line + 1 < to || last_newline && offsets.line_end < state.src.len() {
            text.push('\n');
        }
    }
    (text, mapping)
}

/// A rule of the library whose text is read with [`lines`]. The library drops the indent of the
/// lines that go on with a paragraph outside its quote, and it counts tabs from the start of the line.
struct Reread<R>(PhantomData<R>);

impl<R: BlockRule> BlockRule for Reread<R> {
    fn check(state: &mut BlockState) -> Option<()> {
        R::check(state)
    }

    fn run(state: &mut BlockState) -> Option<(Node, usize)> {
        let start = state.line;
        let (mut node, count) = R::run(state)?;
        let indent = i32::try_from(state.blk_indent).unwrap_or(i32::MAX);
        if let Some(code) = node.cast_mut::<CodeBlock>() {
            code.content = lines(state, start, start + count, indent + state.md.max_indent, false).0 + "\n";
        } else if let Some(fence) = node.cast_mut::<CodeFence>() {
            let end = start + 1 + fence.content.matches('\n').count();
            fence.content = lines(state, start + 1, end, state.line_offsets[start].indent_nonspace, true).0;
        } else {
            let end = start + count - usize::from(node.is::<SetextHeader>());
            let (text, mapping) = lines(state, start, end, indent, false);
            node.children = vec![Node::new(InlineRoot::new(text, mapping))];
        }
        Some((node, count))
    }
}

/// In the node around a quote while the rules are asked where it ends. Its content is read in a
/// node of its own.
#[derive(Debug)]
struct EndOfQuote;

impl NodeExt for EndOfQuote {}

/// A quote, with tabs as wide as in markdown-it.
struct Quote;

impl Quote {
    /// Takes the marker from `line` and tells whether nothing is after it.
    fn open_line(state: &mut BlockState, line: usize) -> bool {
        let offsets = state.line_offsets[line].clone();
        let (_, before) = line_start(state, line);
        let source = &state.src.as_bytes()[..offsets.line_end];
        let mut start = offsets.first_nonspace + 1;
        let mut initial = offsets.indent_nonspace + 1;
        let next = source.get(start);
        let space = matches!(next, Some(b' ' | b'\t'));
        // A tab wider than one column gives one to the marker and stays.
        let wide_tab = next == Some(&b'\t') && (before + initial) % 4 != 3;
        if space && !wide_tab {
            start += 1;
            initial += 1;
        }
        let (mut column, mut text) = (initial, start);
        while let Some(space @ (b' ' | b'\t')) = source.get(text) {
            column += if *space == b' ' { 1 } else { 4 - (column + before + i32::from(wide_tab)) % 4 };
            text += 1;
        }
        let columns = offsets.indent_nonspace + 1 + i32::from(space);
        set_line_start(state, line, Some((start, columns)));
        state.line_offsets[line].first_nonspace = text;
        state.line_offsets[line].indent_nonspace = column - initial;
        text >= offsets.line_end
    }
}

impl BlockRule for Quote {
    fn check(state: &mut BlockState) -> Option<()> {
        BlockquoteScanner::check(state)
    }

    fn run(state: &mut BlockState) -> Option<(Node, usize)> {
        Self::check(state)?;
        let first = state.line;
        let mut before = Vec::new();
        let mut end = first;
        let mut empty = false;
        state.node.ext.insert(EndOfQuote);
        while end < state.line_max && !state.is_empty(end) {
            let start = state.root_ext.get::<LineStarts>().and_then(|starts| starts.0.get(&end).copied());
            let old = (state.line_offsets[end].clone(), start);
            if state.line_indent(end) >= 0 && state.get_line(end).starts_with('>') {
                empty = Self::open_line(state, end);
            } else {
                if empty {
                    break;
                }
                state.line = end;
                if state.test_rules_at_line() {
                    // The rules read this line with no indent around.
                    let indent = i32::try_from(state.blk_indent).unwrap_or(i32::MAX);
                    state.line_offsets[end].indent_nonspace -= indent;
                    before.push(old);
                    break;
                }
                // Only a paragraph can go on in it.
                state.line_offsets[end].indent_nonspace = -1;
            }
            before.push(old);
            end += 1;
        }
        state.node.ext.remove::<EndOfQuote>();

        let indent = std::mem::take(&mut state.blk_indent);
        let line_max = std::mem::replace(&mut state.line_max, end);
        let outside = std::mem::replace(&mut state.node, Node::new(Blockquote));
        state.line = first;
        state.md.block.tokenize(state);
        let count = state.line - first;
        state.line = first;
        state.line_max = line_max;
        state.blk_indent = indent;
        for (line, (offsets, start)) in (first..).zip(before) {
            state.line_offsets[line] = offsets;
            set_line_start(state, line, start);
        }
        Some((std::mem::replace(&mut state.node, outside), count))
    }
}

/// Any list ends a quote or a table. The library asks for what a paragraph does: that it is not
/// empty and starts at 1.
///
/// An application that reads some of those lines as text removes this rule and adds its own, which
/// asks this one for the rest.
pub struct ListAfter;

impl BlockRule for ListAfter {
    fn check(state: &mut BlockState) -> Option<()> {
        if !state.node.is::<TableBody>() && !state.node.ext.contains::<EndOfQuote>() {
            return None;
        }
        let max_indent = state.md.max_indent;
        if state.line_indent(state.line) >= max_indent {
            return None;
        }
        let indent = state.line_offsets[state.line].indent_nonspace;
        let list_indent = state.list_indent.and_then(|indent| i32::try_from(indent).ok());
        let blk_indent = i32::try_from(state.blk_indent).unwrap_or(i32::MAX);
        if list_indent.is_some_and(|list| indent - list >= max_indent && indent < blk_indent) {
            return None;
        }
        let line = state.get_line(state.line);
        let digits = line.bytes().take_while(u8::is_ascii_digit).count();
        let after = match digits {
            0 => line.strip_prefix(['*', '-', '+']),
            1..=9 => line[digits..].strip_prefix(['.', ')']),
            _ => None,
        }?;
        (after.is_empty() || after.starts_with([' ', '\t'])).then_some(())
    }

    fn run(_: &mut BlockState) -> Option<(Node, usize)> {
        None
    }
}

/// How many cells rows shorter than their header can add, as in markdown-it.
const MAX_ADDED_CELLS: usize = 0x10000;

pub(super) struct Table;

fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t')
}

/// `trim` of JavaScript.
fn trim(text: &str) -> &str {
    text.trim_matches(|c: char| c == '\u{feff}' || c.is_whitespace() && c != '\u{85}')
}

fn cells(line: &str) -> Vec<String> {
    let line = trim(line);
    let mut cells = vec![String::new()];
    let mut escaped = false;
    for c in line.chars() {
        let last = cells.last_mut().expect("it starts with one");
        match (c, escaped) {
            ('|', false) => cells.push(String::new()),
            ('|', true) => {
                last.pop();
                last.push('|');
            }
            _ => last.push(c),
        }
        escaped = c == '\\';
    }
    if cells.first().is_some_and(String::is_empty) {
        cells.remove(0);
    }
    if cells.last().is_some_and(String::is_empty) {
        cells.pop();
    }
    cells
}

fn alignments(line: &str) -> Option<Vec<ColumnAlignment>> {
    let mut start = line.chars();
    let (first, second) = (start.next()?, start.next()?);
    // `- ` starts a list.
    if first == '-' && is_space(second) || !line.chars().all(|c| "|-:".contains(c) || is_space(c)) {
        return None;
    }
    let columns: Vec<_> = line.split('|').map(str::trim).collect();
    let mut found = Vec::new();
    for (index, column) in columns.iter().enumerate() {
        if column.is_empty() {
            if index == 0 || index + 1 == columns.len() {
                continue;
            }
            return None;
        }
        let dashes = column.strip_prefix(':').unwrap_or(column);
        let dashes = dashes.strip_suffix(':').unwrap_or(dashes);
        if dashes.is_empty() || dashes.contains(':') || dashes.contains(is_space) {
            return None;
        }
        found.push(match (column.starts_with(':'), column.ends_with(':')) {
            (true, true) => ColumnAlignment::Center,
            (false, true) => ColumnAlignment::Right,
            (true, false) => ColumnAlignment::Left,
            (false, false) => ColumnAlignment::None,
        });
    }
    Some(found)
}

fn header(state: &BlockState) -> Option<(Vec<String>, Vec<ColumnAlignment>)> {
    let (line, next) = (state.line, state.line + 1);
    let inside = |line| (0..state.md.max_indent).contains(&state.line_indent(line));
    if next >= state.line_max || !inside(next) || state.line_indent(line) >= state.md.max_indent {
        return None;
    }
    let alignments = alignments(state.get_line(next))?;
    let text = state.get_line(line);
    let header = cells(text);
    let fits = !header.is_empty() && header.len() == alignments.len();
    (text.contains('|') && fits).then_some((header, alignments))
}

fn row(state: &BlockState, cells: Vec<String>) -> Node {
    let mut row = Node::new(TableRow);
    row.srcmap = state.get_map(state.line, state.line);
    let start = row.srcmap.map_or(0, |map| map.get_byte_offsets().0);
    for text in cells {
        let mut cell = Node::new(TableCell);
        let text = trim(&text);
        if !text.is_empty() {
            // Where a letter was in the source is not kept: nothing asks for it.
            cell.children.push(Node::new(InlineRoot::new(text.to_owned(), vec![(0, start)])));
        }
        row.children.push(cell);
    }
    row
}

impl BlockRule for Table {
    fn check(state: &mut BlockState) -> Option<()> {
        // A table only ends a paragraph.
        let list = state.node.is::<BulletList>() || state.node.is::<OrderedList>();
        if list || state.node.is::<TableBody>() || state.node.ext.contains::<EndOfQuote>() {
            return None;
        }
        header(state).map(|_| ())
    }

    fn run(state: &mut BlockState) -> Option<(Node, usize)> {
        let (names, alignments) = header(state)?;
        let columns = names.len();
        let start = state.line;
        let mut table = Node::new(tables::Table { alignments });
        let mut head = Node::new(TableHead);
        head.srcmap = state.get_map(start, start);
        head.children.push(row(state, names));
        table.children.push(head);

        let outside = std::mem::replace(&mut state.node, Node::new(TableBody));
        state.line += 2;
        let mut added = 0_usize;
        while state.line < state.line_max
            && (0..state.md.max_indent).contains(&state.line_indent(state.line))
            && !trim(state.get_line(state.line)).is_empty()
            && !state.test_rules_at_line()
        {
            let mut cells = cells(state.get_line(state.line));
            // As there, a longer row makes up for a shorter one.
            added = (added + columns).saturating_sub(cells.len());
            if added > MAX_ADDED_CELLS {
                break;
            }
            cells.resize(columns, String::new());
            let row = row(state, cells);
            state.node.children.push(row);
            state.line += 1;
        }
        let mut body = std::mem::replace(&mut state.node, outside);
        let lines = state.line - start;
        if !body.children.is_empty() {
            body.srcmap = state.get_map(start + 2, state.line - 1);
            table.children.push(body);
        }
        state.line = start;
        Some((table, lines))
    }
}

/// A backslash before a space, which stays outside so that it can end the line.
struct LoneBackslash;

impl InlineRule for LoneBackslash {
    const MARKER: char = '\\';

    fn run(state: &mut InlineState) -> Option<(Node, usize)> {
        let found = state.src[state.pos..state.pos_max].starts_with("\\ ");
        let text = || TextSpecial { content: "\\".into(), markup: "\\".into(), info: "escape" };
        found.then(|| (Node::new(text()), 1))
    }
}

/// The description of an image as it was written, in the image's node.
#[derive(Debug)]
pub(super) struct Label(pub(super) String);

impl NodeExt for Label {}

struct Image;

impl InlineRule for Image {
    const MARKER: char = '!';

    fn check(state: &mut InlineState) -> Option<usize> {
        LinkPrefixScanner::<'!', true>::check(state)
    }

    fn run(state: &mut InlineState) -> Option<(Node, usize)> {
        let (mut image, length) = LinkPrefixScanner::<'!', true>::run(state)?;
        let start = state.pos;
        let mut open = 1;
        state.pos += 2;
        while let Some(c) = state.src[state.pos..state.pos_max].chars().next() {
            open -= usize::from(c == ']');
            if open == 0 {
                break;
            }
            let before = state.pos;
            state.md.inline.skip_token(state);
            open += usize::from(c == '[' && state.pos == before + 1);
        }
        image.ext.insert(Label(state.src[start + 2..state.pos].to_owned()));
        state.pos = start;
        Some((image, length))
    }
}

/// `scan_delims` of the library, with the symbols and the spaces of markdown-it: how many markers
/// there are, and whether they can open and close.
fn scan(state: &InlineState, marker: char) -> (usize, bool, bool) {
    static SYMBOL: OnceLock<Regex> = OnceLock::new();
    let symbol = SYMBOL.get_or_init(|| Regex::new(r"[\p{P}\p{S}]").expect("it is constant"));
    let kind = |c: Option<char>| {
        let c = c.unwrap_or(' ');
        let space = c.is_whitespace() && !matches!(c, '\u{85}' | '\u{2028}' | '\u{2029}');
        (space, !space && symbol.is_match(c.encode_utf8(&mut [0; 4])))
    };
    let rest = &state.src[state.pos..state.pos_max];
    let after = rest.trim_start_matches(marker);
    let (space_before, symbol_before) = kind(state.src[..state.pos].chars().next_back());
    let (space_after, symbol_after) = kind(after.chars().next());
    let left = !space_after && (!symbol_after || space_before || symbol_before);
    let right = !space_before && (!symbol_before || space_after || symbol_after);
    let split = marker != '_';
    let open = left && (split || !right || symbol_before);
    let close = right && (split || !left || symbol_after);
    (rest.len() - after.len(), open, close)
}

/// The places before which nothing opens a pair, for each kind of run that looked.
#[derive(Debug, Default)]
struct NoOpener<const MARKER: char>([usize; 6]);

impl<const MARKER: char> NodeExt for NoOpener<MARKER> {}

/// `*`, `_` and `~~`. The library takes the length of a pair from the source, which overflows if
/// the lines between have a prefix, and looks at the lengths of the runs of `~`.
pub(super) struct Pair<const MARKER: char>;

impl<const MARKER: char> InlineRule for Pair<MARKER> {
    const MARKER: char = MARKER;

    fn check(_: &mut InlineState) -> Option<usize> {
        None
    }

    fn run(state: &mut InlineState) -> Option<(Node, usize)> {
        if !state.src[state.pos..state.pos_max].starts_with(MARKER) {
            return None;
        }
        let (length, open, close) = scan(state, MARKER);
        // The odd `~` of a run is text, and one alone does not pair.
        let odd = usize::from(MARKER == '~') * (length % 2);
        if length == odd {
            return None;
        }
        let mut closer = EmphMarker { marker: MARKER, length, remaining: length - odd, open, close };
        if closer.close {
            close_pairs::<MARKER>(state, &mut closer);
        }
        if odd == 1 {
            let text = EmphMarker { marker: MARKER, length: 1, remaining: 1, open: false, close: false };
            state.node.children.push(Node::new(text));
        }
        let node = match closer.remaining {
            0 => state.node.children.pop()?,
            _ => Node::new(closer),
        };
        Some((node, length))
    }
}

/// The rule of 3 of CommonMark.
fn never_pair(opener: &EmphMarker, closer: &EmphMarker) -> bool {
    opener.marker != '~'
        && (opener.close || closer.open)
        && (opener.length + closer.length).is_multiple_of(3)
        && !(opener.length.is_multiple_of(3) && closer.length.is_multiple_of(3))
}

fn close_pairs<const MARKER: char>(state: &mut InlineState, closer: &mut EmphMarker) {
    let kind = usize::from(closer.open) * 3 + closer.length % 3;
    let bottom = state.node.ext.get_or_insert_default::<NoOpener<MARKER>>().0[kind];
    let end = state.node.children.len();
    let mut paired = false;
    for index in (bottom..end).rev() {
        let Some(opener) = state.node.children[index].cast::<EmphMarker>() else { continue };
        if !opener.open || opener.marker != MARKER || never_pair(opener, closer) {
            continue;
        }
        let mut opener = opener.clone();
        loop {
            let double = opener.remaining >= 2 && closer.remaining >= 2;
            let mut pair = match (MARKER, double) {
                ('~', true) => Node::new(Strikethrough { marker: MARKER }),
                (_, true) => Node::new(Strong { marker: MARKER }),
                ('~', false) => break,
                (_, false) if opener.remaining.min(closer.remaining) == 0 => break,
                (_, false) => Node::new(Em { marker: MARKER }),
            };
            let length = 1 + usize::from(double);
            opener.remaining -= length;
            closer.remaining -= length;
            pair.children = state.node.children.split_off(index + 1);
            if opener.remaining == 0 {
                state.node.children.pop();
            }
            state.node.children.push(pair);
            paired = true;
        }
        if opener.remaining > 0 {
            state.node.children[index].replace(opener);
        }
        if closer.remaining == 0 {
            return;
        }
    }
    let bottoms = state.node.ext.get_or_insert_default::<NoOpener<MARKER>>();
    bottoms.0[kind] = if paired { 0 } else { end };
}
