use std::collections::HashMap;

use markdown_it::parser::linkfmt::{LinkFormatter, MDLinkFormatter};
use markdown_it::parser::inline::{Text, TextSpecial};
use markdown_it::plugins::cmark::{self, block, inline};
use markdown_it::plugins::extra::{self, tables::ColumnAlignment};
use markdown_it::{MarkdownIt, Node as AstNode, NodeValue};
use mdurl::urlencode;
use serde_json::Value;

use crate::MarkdownError;

mod rules;

pub use rules::ListAfter;

/// How many quotes, lists, items and images can be inside one another. There markdown-it loses the
/// text; here it is an error.
const MAX_NESTING: usize = 100;

/// A Markdown-it-compatible token consumed by the configurable parser.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Token {
    pub kind: String,
    pub tag: String,
    pub attributes: HashMap<String, String>,
    pub content: String,
    pub children: Vec<Token>,
    pub info: String,
    pub markup: String,
    pub hidden: bool,
    /// The first source line of a block, from 0. Inline and closing tokens have none.
    pub line: Option<usize>,
    /// How many blocks or marks are open around the token.
    pub level: usize,
    /// 1 opens, -1 closes, 0 stands alone.
    pub nesting: i8,
}

impl Token {
    pub fn new(kind: impl Into<String>, tag: impl Into<String>) -> Self {
        let kind = kind.into();
        let nesting = if kind.ends_with("_open") { 1 } else { -i8::from(kind.ends_with("_close")) };
        Self { kind, tag: tag.into(), nesting, ..Self::default() }
    }

    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attributes.get(name).map(String::as_str)
    }

    #[must_use]
    pub fn with_content(mut self, content: impl Into<String>) -> Self {
        self.content = content.into();
        self
    }

    #[must_use]
    pub fn with_attr(mut self, name: &str, value: impl Into<String>) -> Self {
        self.attributes.insert(name.to_owned(), value.into());
        self
    }
}

pub trait MarkdownTokenizer: Send + Sync {
    fn tokenize(&self, source: &str, environment: &mut Value) -> Result<Vec<Token>, MarkdownError>;
}

impl<F> MarkdownTokenizer for F
where
    F: Fn(&str, &mut Value) -> Result<Vec<Token>, MarkdownError> + Send + Sync,
{
    fn tokenize(&self, source: &str, environment: &mut Value) -> Result<Vec<Token>, MarkdownError> {
        self(source, environment)
    }
}

/// What an application's block or inline rule returns: the tokens it stands for.
#[derive(Debug)]
pub struct TokenNode {
    tokens: Vec<Token>,
    block: bool,
}

impl TokenNode {
    /// The node of a `BlockRule`.
    pub fn block(tokens: Vec<Token>) -> AstNode {
        AstNode::new(Self { tokens, block: true })
    }

    /// The node of an `InlineRule`.
    pub fn inline(tokens: Vec<Token>) -> AstNode {
        AstNode::new(Self { tokens, block: false })
    }
}

impl NodeValue for TokenNode {}

/// Changes the block tokens of a document. It gets the source with `\n` line ends.
pub type TokenRule = Box<dyn Fn(&mut Vec<Token>, &str) + Send + Sync>;

/// A CommonMark tokenizer with HTML parsing disabled and optional extensions.
pub struct CommonMarkTokenizer {
    parser: MarkdownIt,
    token_rules: Vec<TokenRule>,
}

impl CommonMarkTokenizer {
    /// Reads GFM tables.
    #[must_use]
    pub fn with_tables(self) -> Self {
        self.with_rules(|parser| {
            parser.block.add_rule::<rules::Table>().before_all();
        })
    }

    /// Reads `~~strikethrough~~`.
    #[must_use]
    pub fn with_strikethrough(self) -> Self {
        self.with_rules(|parser| {
            parser.inline.add_rule::<rules::Pair<'~'>>().before_all();
        })
    }

    /// Adds block and inline rules, which return a [`TokenNode`].
    #[must_use]
    pub fn with_rules(mut self, add: impl FnOnce(&mut MarkdownIt)) -> Self {
        add(&mut self.parser);
        self
    }

    /// Adds a function that runs over the finished tokens, after those added before.
    #[must_use]
    pub fn with_token_rule(mut self, rule: impl Fn(&mut Vec<Token>, &str) + Send + Sync + 'static) -> Self {
        self.token_rules.push(Box::new(rule));
        self
    }
}

impl Default for CommonMarkTokenizer {
    fn default() -> Self {
        let mut parser = MarkdownIt::new();
        cmark::add(&mut parser);
        rules::add(&mut parser);
        parser.link_formatter = Box::new(CommonMarkLinkFormatter);
        Self { parser, token_rules: Vec::new() }
    }
}

#[derive(Debug)]
struct CommonMarkLinkFormatter;

impl LinkFormatter for CommonMarkLinkFormatter {
    fn validate_link(&self, url: &str) -> Option<()> {
        MDLinkFormatter::new().validate_link(url.trim())
    }

    fn normalize_link(&self, url: &str) -> String {
        let mut parsed = mdurl::parse_url(url);
        recode_hostname(&mut parsed, |label| {
            if label.is_ascii() {
                Some(label.to_owned())
            } else {
                idna::punycode::encode_str(label).map(|encoded| format!("xn--{encoded}"))
            }
        });
        urlencode::encode(&parsed.to_string(), urlencode::ENCODE_DEFAULT_CHARS, true).into_owned()
    }

    fn normalize_link_text(&self, url: &str) -> String {
        let mut parsed = mdurl::parse_url(url);
        recode_hostname(&mut parsed, |label| {
            label.strip_prefix("xn--").map_or_else(
                || Some(label.to_owned()),
                |encoded| idna::punycode::decode_to_string(&encoded.to_ascii_lowercase()),
            )
        });
        urlencode::decode(&parsed.to_string(), urlencode::DECODE_DEFAULT_CHARS.add(b'%')).into_owned()
    }
}

fn recode_hostname(url: &mut mdurl::Url, recode: impl Fn(&str) -> Option<String>) {
    if !matches!(url.protocol.as_deref(), None | Some("http:" | "https:" | "mailto:")) {
        return;
    }
    if let Some(hostname) = &mut url.hostname {
        if let Some(labels) = hostname.split(['.', '\u{3002}', '\u{ff0e}', '\u{ff61}'])
            .map(recode).collect::<Option<Vec<_>>>()
        {
            *hostname = labels.join(".");
        }
    }
}

impl MarkdownTokenizer for CommonMarkTokenizer {
    fn tokenize(&self, source: &str, _environment: &mut Value) -> Result<Vec<Token>, MarkdownError> {
        let source = &source.replace("\r\n", "\n").replace('\r', "\n").replace('\0', "\u{fffd}");
        let root = self.parser.parse(source);
        let line_starts: Vec<_> = std::iter::once(0).chain(source.match_indices('\n').map(|(at, _)| at + 1)).collect();
        let mut converter = Converter { source, line_starts: &line_starts, depth: 0, tokens: Vec::new() };
        converter.emit_children(&root.children)?;
        let mut tokens = converter.tokens;
        set_levels(&mut tokens);
        for rule in &self.token_rules {
            rule(&mut tokens, source);
        }
        Ok(tokens)
    }
}

fn set_levels(tokens: &mut [Token]) {
    let mut level = 0_usize;
    for token in tokens {
        if token.nesting < 0 {
            level = level.saturating_sub(1);
        }
        token.level = level;
        if token.nesting > 0 {
            level += 1;
        }
        set_levels(&mut token.children);
    }
}

struct Converter<'a> {
    source: &'a str,
    line_starts: &'a [usize],
    depth: usize,
    tokens: Vec<Token>,
}

impl Converter<'_> {
    fn emit_children(&mut self, children: &[AstNode]) -> Result<(), MarkdownError> {
        for child in children {
            self.emit(child)?;
        }
        Ok(())
    }

    fn emit(&mut self, node: &AstNode) -> Result<(), MarkdownError> {
        let first = self.tokens.len();
        let list = node.is::<block::list::OrderedList>() || node.is::<block::list::BulletList>();
        let block = is_block(node);
        let nested = block || node.is::<inline::image::Image>();
        if nested && self.depth >= MAX_NESTING {
            return Err(MarkdownError::TooNested(MAX_NESTING));
        }
        // An item is one more.
        let levels = usize::from(nested) + usize::from(list);
        self.depth += levels;
        // Nothing limits the marks inside one another.
        stacker::maybe_grow(64 * 1024, 1024 * 1024, || self.emit_node(node))?;
        self.depth -= levels;
        if block {
            let line = self.line(node);
            if let Some(token) = self.tokens.get_mut(first) {
                token.line = token.line.or(line);
            }
        }
        Ok(())
    }

    fn line(&self, node: &AstNode) -> Option<usize> {
        let (from, _) = node.srcmap?.get_byte_offsets();
        Some(self.line_starts.partition_point(|start| *start <= from) - 1)
    }

    fn emit_node(&mut self, node: &AstNode) -> Result<(), MarkdownError> {
        if let Some(text) = node.cast::<Text>() {
            self.tokens.push(Token::new("text", "").with_content(&text.content));
        } else if let Some(text) = node.cast::<TextSpecial>() {
            self.tokens.push(Token::new("text", "").with_content(&text.content));
        } else if node.is::<block::paragraph::Paragraph>() {
            self.emit_inline_block("paragraph", "p", &node.children, false)?;
        } else if node.is::<block::blockquote::Blockquote>() {
            self.emit_container("blockquote", "blockquote", &node.children)?;
        } else if let Some(heading) = node.cast::<block::heading::ATXHeading>() {
            self.emit_inline_block("heading", &format!("h{}", heading.level), &node.children, false)?;
        } else if let Some(heading) = node.cast::<block::lheading::SetextHeader>() {
            self.emit_inline_block("heading", &format!("h{}", heading.level), &node.children, false)?;
        } else if let Some(list) = node.cast::<block::list::OrderedList>() {
            let mut open = Token::new("ordered_list_open", "ol");
            open.markup.push(list.marker);
            if list.start != 1 {
                open = open.with_attr("start", list.start.to_string());
            }
            self.emit_list(open, "ordered_list_close", &node.children)?;
        } else if let Some(list) = node.cast::<block::list::BulletList>() {
            let mut open = Token::new("bullet_list_open", "ul");
            open.markup.push(list.marker);
            self.emit_list(open, "bullet_list_close", &node.children)?;
        } else if let Some(code) = node.cast::<block::code::CodeBlock>() {
            self.tokens.push(Token::new("code_block", "code").with_content(&code.content));
        } else if let Some(fence) = node.cast::<block::fence::CodeFence>() {
            let mut token = Token::new("fence", "code").with_content(&fence.content);
            token.info = fence.info.clone();
            token.markup = fence.marker.to_string().repeat(fence.marker_len);
            self.tokens.push(token);
        } else if node.is::<block::hr::ThematicBreak>() {
            self.tokens.push(Token::new("hr", "hr"));
        } else if node.is::<block::reference::Definition>() {
            // CommonMark uses definitions to resolve links rather than emitting content.
        } else if node.is::<inline::newline::Hardbreak>() {
            self.tokens.push(Token::new("hardbreak", "br"));
        } else if node.is::<inline::newline::Softbreak>() {
            self.tokens.push(Token::new("softbreak", "br"));
        } else if node.is::<inline::emphasis::Em>() {
            self.emit_container("em", "em", &node.children)?;
        } else if node.is::<inline::emphasis::Strong>() {
            self.emit_container("strong", "strong", &node.children)?;
        } else if let Some(code) = node.cast::<inline::backticks::CodeInline>() {
            let content = self.inline_code_content(node, code.marker_len);
            let mut token = Token::new("code_inline", "code").with_content(content);
            token.markup = "`".repeat(code.marker_len);
            self.tokens.push(token);
        } else if let Some(link) = node.cast::<inline::link::Link>() {
            self.emit_link(&link.url, link.title.as_deref(), &node.children)?;
        } else if let Some(link) = node.cast::<inline::autolink::Autolink>() {
            self.emit_link(&link.url, None, &node.children)?;
        } else if node.is::<extra::strikethrough::Strikethrough>() {
            self.emit_container("s", "s", &node.children)?;
        } else if let Some(custom) = node.cast::<TokenNode>() {
            self.tokens.extend(custom.tokens.iter().cloned());
        } else if let Some(table) = node.cast::<extra::tables::Table>() {
            self.emit_table(&table.alignments, &node.children)?;
        } else if let Some(image) = node.cast::<inline::image::Image>() {
            let mut token = Token::new("image", "img").with_attr("src", &image.url).with_attr("alt", "");
            token.children = self.inline_tokens(&node.children, false)?;
            token.content = node.ext.get::<rules::Label>().map_or_else(String::new, |label| label.0.clone());
            if let Some(title) = &image.title {
                token = token.with_attr("title", title);
            }
            self.tokens.push(token);
        } else {
            return Err(MarkdownError::UnsupportedToken(node.name().to_owned()));
        }
        Ok(())
    }

    fn emit_container(&mut self, kind: &str, tag: &str, children: &[AstNode]) -> Result<(), MarkdownError> {
        self.tokens.push(Token::new(format!("{kind}_open"), tag));
        self.emit_children(children)?;
        self.tokens.push(Token::new(format!("{kind}_close"), tag));
        Ok(())
    }

    fn emit_table(&mut self, alignments: &[ColumnAlignment], sections: &[AstNode]) -> Result<(), MarkdownError> {
        self.tokens.push(Token::new("table_open", "table"));
        for section in sections {
            let head = section.is::<extra::tables::TableHead>();
            let (kind, cell_kind) = if head { ("thead", "th") } else { ("tbody", "td") };
            self.open_at(kind, kind, section);
            for row in &section.children {
                self.open_at("tr", "tr", row);
                for (index, cell) in row.children.iter().enumerate() {
                    let open = self.tokens.len();
                    self.emit_inline_block(cell_kind, cell_kind, &cell.children, false)?;
                    let align = match alignments.get(index) {
                        Some(ColumnAlignment::Left) => "left",
                        Some(ColumnAlignment::Center) => "center",
                        Some(ColumnAlignment::Right) => "right",
                        Some(ColumnAlignment::None) | None => continue,
                    };
                    self.tokens[open].attributes.insert("style".to_owned(), format!("text-align:{align}"));
                }
                self.tokens.push(Token::new("tr_close", "tr"));
            }
            self.tokens.push(Token::new(format!("{kind}_close"), kind));
        }
        self.tokens.push(Token::new("table_close", "table"));
        Ok(())
    }

    fn open_at(&mut self, kind: &str, tag: &str, node: &AstNode) {
        let mut open = Token::new(format!("{kind}_open"), tag);
        open.line = self.line(node);
        self.tokens.push(open);
    }

    fn emit_link(&mut self, url: &str, title: Option<&str>, children: &[AstNode]) -> Result<(), MarkdownError> {
        let mut open = Token::new("link_open", "a").with_attr("href", url);
        if let Some(title) = title {
            open = open.with_attr("title", title);
        }
        self.tokens.push(open);
        self.emit_children(children)?;
        self.tokens.push(Token::new("link_close", "a"));
        Ok(())
    }

    fn emit_inline_block(&mut self, kind: &str, tag: &str, children: &[AstNode], hidden: bool) -> Result<(), MarkdownError> {
        let mut open = Token::new(format!("{kind}_open"), tag);
        open.hidden = hidden;
        let mut close = Token::new(format!("{kind}_close"), tag);
        close.hidden = hidden;
        let mut inline = Token::new("inline", "");
        inline.children = self.inline_tokens(children, true)?;
        self.tokens.extend([open, inline, close]);
        Ok(())
    }

    fn inline_tokens(&self, children: &[AstNode], merge_text: bool) -> Result<Vec<Token>, MarkdownError> {
        let mut child_parser = Self { source: self.source, line_starts: self.line_starts, depth: self.depth, tokens: Vec::new() };
        child_parser.emit_children(children)?;
        if !merge_text {
            return Ok(child_parser.tokens);
        }
        let mut tokens: Vec<Token> = Vec::new();
        for token in child_parser.tokens {
            if let Some(previous) = tokens.last_mut() {
                if previous.kind == "text" && token.kind == "text" {
                    previous.content.push_str(&token.content);
                    continue;
                }
            }
            tokens.push(token);
        }
        Ok(tokens)
    }

    fn emit_list(&mut self, open: Token, close_kind: &str, items: &[AstNode]) -> Result<(), MarkdownError> {
        let mut close = Token::new(close_kind, &open.tag);
        close.markup.clone_from(&open.markup);
        self.tokens.push(open);
        for item in items {
            self.open_at("list_item", "li", item);
            let mut index = 0;
            while index < item.children.len() {
                let child = &item.children[index];
                if is_block(child) {
                    self.emit(child)?;
                    index += 1;
                } else {
                    // The native tokenizer flattens paragraphs in tight lists.
                    // Markdown-it keeps hidden paragraph wrappers around them.
                    let count = item.children[index..].iter().take_while(|child| !is_block(child)).count();
                    self.emit_inline_block("paragraph", "p", &item.children[index..index + count], true)?;
                    index += count;
                }
            }
            self.tokens.push(Token::new("list_item_close", "li"));
        }
        self.tokens.push(close);
        Ok(())
    }

    fn inline_code_content(&self, node: &AstNode, marker_length: usize) -> String {
        let text = node.children.first().and_then(|child| child.cast::<Text>())
            .map_or_else(String::new, |text| text.content.clone());
        if !text.bytes().all(|byte| byte == b' ') {
            return text;
        }
        // CommonMark leaves an all-space span intact. The native tokenizer
        // normalizes surrounding spaces before exposing the AST.
        let Some((from, to)) = node.srcmap.as_ref().map(markdown_it::common::sourcemap::SourcePos::get_byte_offsets) else {
            return text;
        };
        self.source.get(from + marker_length..to.saturating_sub(marker_length))
            .filter(|raw| raw.bytes().all(|byte| byte == b' '))
            .map_or(text, str::to_owned)
    }
}

fn is_block(node: &AstNode) -> bool {
    node.is::<block::paragraph::Paragraph>()
        || node.is::<block::blockquote::Blockquote>()
        || node.is::<block::heading::ATXHeading>()
        || node.is::<block::lheading::SetextHeader>()
        || node.is::<block::list::OrderedList>()
        || node.is::<block::list::BulletList>()
        || node.is::<block::code::CodeBlock>()
        || node.is::<block::fence::CodeFence>()
        || node.is::<block::hr::ThematicBreak>()
        || node.is::<block::reference::Definition>()
        || node.is::<extra::tables::Table>()
        || node.cast::<TokenNode>().is_some_and(|custom| custom.block)
}
