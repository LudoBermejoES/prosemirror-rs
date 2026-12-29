//! Rules of markdown-it 14 where the `markdown-it` crate reads something else.

use markdown_it::generics::inline::emph_pair::EmphMarker;
use markdown_it::parser::block::{BlockRule, BlockState};
use markdown_it::parser::extset::NodeExt;
use markdown_it::parser::inline::{InlineRoot, InlineRule, InlineState, TextSpecial};
use markdown_it::plugins::cmark::block::blockquote::BlockquoteScanner;
use markdown_it::plugins::cmark::block::list::{BulletList, OrderedList};
use markdown_it::plugins::cmark::inline::emphasis::{Em, Strong};
use markdown_it::plugins::extra::strikethrough::Strikethrough;
use markdown_it::plugins::extra::tables::{self, ColumnAlignment, TableBody, TableCell, TableHead, TableRow};
use markdown_it::{MarkdownIt, Node};

pub(super) fn add(parser: &mut MarkdownIt) {
    parser.block.add_rule::<Quote>().before::<BlockquoteScanner>();
    parser.block.add_rule::<ListAfter>().before::<BlockquoteScanner>();
    parser.inline.add_rule::<LoneBackslash>().before_all();
    parser.inline.add_rule::<Pair<'*'>>().before_all();
    parser.inline.add_rule::<Pair<'_'>>().before_all();
}

/// In the node around a quote while the rules are asked where it ends. Its content is read in a
/// node of its own.
#[derive(Debug)]
struct EndOfQuote;

impl NodeExt for EndOfQuote {}

struct Quote;

impl BlockRule for Quote {
    fn check(state: &mut BlockState) -> Option<()> {
        BlockquoteScanner::check(state)
    }

    fn run(state: &mut BlockState) -> Option<(Node, usize)> {
        state.node.ext.insert(EndOfQuote);
        let found = BlockquoteScanner::run(state);
        state.node.ext.remove::<EndOfQuote>();
        found
    }
}

/// Any list ends a quote or a table. The library asks for what a paragraph does: that it is not
/// empty and starts at 1.
struct ListAfter;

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

fn cells(line: &str) -> Vec<String> {
    let line = line.trim();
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
        let text = text.trim();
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
            && !state.is_empty(state.line)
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
        let run = state.scan_delims(state.pos, MARKER != '_');
        let mut closer = EmphMarker {
            marker: MARKER,
            length: run.length,
            remaining: run.length,
            open: run.can_open,
            close: run.can_close,
        };
        if closer.close {
            close_pairs::<MARKER>(state, &mut closer);
        }
        let node = match closer.remaining {
            0 => state.node.children.pop()?,
            _ => Node::new(closer),
        };
        Some((node, run.length))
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
