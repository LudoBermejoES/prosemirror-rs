//! What 1.13.5 to 1.13.9 changed in the serializer, and the tokenizer's options.

use prosemirror_markdown::markdown_it::parser::block::{BlockRule, BlockState};
use prosemirror_markdown::markdown_it::parser::inline::{InlineRule, InlineState};
use prosemirror_markdown::markdown_it::Node as AstNode;
use prosemirror_markdown::{
    default_markdown_serializer, schema, CommonMarkTokenizer, MarkdownParser, MarkdownSerializer, MarkdownSerializerOptions,
    MarkdownTokenizer, ParseSpec, Token, TokenNode,
};
use serde_json::{json, Value};
use std::sync::Arc;

/// The tokens as text: `kind@line` for blocks, the inline ones in parentheses.
fn outline(tokenizer: &CommonMarkTokenizer, source: &str) -> String {
    fn write(tokens: &[Token]) -> String {
        let parts: Vec<_> = tokens.iter().map(|token| match token.kind.as_str() {
            "text" => format!("'{}'", token.content),
            "inline" => format!("({})", write(&token.children)),
            kind => {
                let line = token.line.map_or_else(String::new, |line| format!("@{line}"));
                let style = token.attr("style").map_or_else(String::new, |style| format!("[{style}]"));
                format!("{kind}{line}{style}")
            }
        }).collect();
        parts.join(" ")
    }
    write(&tokenizer.tokenize(source, &mut json!({})).unwrap())
}

#[test]
fn serializes_as_1_13_9() {
    let cases: Vec<Value> = serde_json::from_str(include_str!("serializer_1_13_9.json")).unwrap();
    for case in cases {
        let doc = schema().node_from_json(&case["doc"]).unwrap();
        assert_eq!(default_markdown_serializer().serialize(&doc).unwrap(), case["text"].as_str().unwrap(), "{case}");
    }
}

#[test]
fn reads_tables_and_strikethrough_only_when_asked() {
    let source = "| a |\n| :-: |\n| ~~b~~ |";
    assert_eq!(
        outline(&CommonMarkTokenizer::default(), source),
        "paragraph_open@0 ('| a |' softbreak '| :-: |' softbreak '| ~~b~~ |') paragraph_close",
    );
    assert_eq!(
        outline(&CommonMarkTokenizer::default().with_tables().with_strikethrough(), source),
        "table_open@0 thead_open@0 tr_open@0 th_open[text-align:center] ('a') th_close tr_close thead_close \
         tbody_open@2 tr_open@2 td_open[text-align:center] (s_open 'b' s_close) td_close tr_close tbody_close table_close",
    );
}

#[test]
fn an_escaped_pipe_before_an_emphasis_does_not_panic() {
    let tokenizer = CommonMarkTokenizer::default().with_tables();
    assert!(outline(&tokenizer, "a | b\n--- | ---\n\\| *c* | *d\\|*").contains("'| ' em_open 'c' em_close"));
}

/// The expected tokens are those of markdown-it 14.3.0.
#[test]
fn files_edited_by_hand_are_read_as_markdown_it() {
    let tokenizer = CommonMarkTokenizer::default().with_tables().with_strikethrough();
    let table = |head: &str, body: &str| {
        format!("table_open@0 thead_open@0 tr_open@0 {head} tr_close thead_close tbody_open@2 tr_open@2 {body} tr_close tbody_close table_close")
    };
    let after_table = table("th_open ('a') th_close", "td_open ('b') td_close");
    let pipes = table("th_open ('a') th_close th_open ('b') th_close", "td_open ('c|') td_close td_open ('d') td_close");
    let quote = "blockquote_open@0 paragraph_open@0 ('q') paragraph_close blockquote_close";
    let cases = [
        ("> q\n3.", format!("{quote} ordered_list_open@1 list_item_open@1 list_item_close ordered_list_close")),
        ("> q\n*", format!("{quote} bullet_list_open@1 list_item_open@1 list_item_close bullet_list_close")),
        ("| a |\n|---|\n| b |\n3.", format!("{after_table} ordered_list_open@3 list_item_open@3 list_item_close ordered_list_close")),
        ("q\n3.", "paragraph_open@0 ('q' softbreak '3.') paragraph_close".into()),
        ("| a | b |\n|---|---|\n| c\\|| d |", pipes),
        ("a | b\\ \nc", "paragraph_open@0 ('a | b\\' softbreak 'c') paragraph_close".into()),
        ("~~a~~~~b~~", "paragraph_open@0 (s_open 'a' s_close s_open 'b' s_close) paragraph_close".into()),
        ("**~~x**~~", "paragraph_open@0 (strong_open '~~x' strong_close '~~') paragraph_close".into()),
        ("~~a **b~~ c**", "paragraph_open@0 (s_open 'a **b' s_close ' c**') paragraph_close".into()),
        // The library's length of this pair overflows.
        ("> *a\n> b*", "blockquote_open@0 paragraph_open@0 (em_open 'a' softbreak 'b' em_close) paragraph_close blockquote_close".into()),
    ];
    for (source, expected) in cases {
        assert_eq!(outline(&tokenizer, source), expected, "{source:?}");
    }
}

#[test]
fn long_runs_and_wide_tables_end() {
    let tokenizer = CommonMarkTokenizer::default().with_tables().with_strikethrough();
    for piece in ["*a ", "a* ", "~~a ", "a~~ ", "_a", "*a_ ", "~~~~a*"] {
        outline(&tokenizer, &piece.repeat(10_000));
    }
    let wide = format!("{}|\n{}|\n{}", "|a".repeat(2_000), "|-".repeat(2_000), "|b\n".repeat(2_000));
    assert!(outline(&tokenizer, &wide).matches("td_open").count() <= 0x10000 + 2_000);
}

#[test]
fn a_table_wins_over_a_fence() {
    assert!(outline(&CommonMarkTokenizer::default().with_tables(), "~~~a | b\n--- | ---").starts_with("table_open@0"));
}

#[test]
fn lines_and_levels_follow_the_source() {
    let tokenizer = CommonMarkTokenizer::default();
    assert_eq!(
        outline(&tokenizer, "a\r\n\r\n> - b\r\n> - c\r\n\r\n```\r\nd\r\n```"),
        "paragraph_open@0 ('a') paragraph_close blockquote_open@2 bullet_list_open@2 \
         list_item_open@2 paragraph_open ('b') paragraph_close list_item_close \
         list_item_open@3 paragraph_open ('c') paragraph_close list_item_close \
         bullet_list_close blockquote_close fence@5",
    );
    let tokens = tokenizer.tokenize("> a", &mut json!({})).unwrap();
    let levels: Vec<_> = tokens.iter().map(|token| (token.level, token.nesting)).collect();
    assert_eq!(levels, [(0, 1), (1, 1), (2, 0), (1, -1), (0, -1)]);
}

struct LabelRule;
impl BlockRule for LabelRule {
    fn check(_: &mut BlockState) -> Option<()> {
        None
    }

    fn run(state: &mut BlockState) -> Option<(AstNode, usize)> {
        let label = state.get_line(state.line).strip_prefix("%% ")?;
        Some((TokenNode::block(vec![Token::new("label", "").with_content(label)]), 1))
    }
}

struct RefRule;
impl InlineRule for RefRule {
    const MARKER: char = '<';

    fn run(state: &mut InlineState) -> Option<(AstNode, usize)> {
        let rest = state.src[state.pos..state.pos_max].strip_prefix("<!--ref:")?;
        let id = &rest[..rest.find("-->")?];
        Some((TokenNode::inline(vec![Token::new("ref", "").with_attr("id", id)]), "<!--ref:-->".len() + id.len()))
    }
}

#[test]
fn an_application_adds_block_inline_and_token_rules() {
    let tokenizer = CommonMarkTokenizer::default()
        .with_rules(|parser| {
            parser.block.add_rule::<LabelRule>().before_all();
            parser.inline.add_rule::<RefRule>();
        })
        .with_token_rule(|tokens, source| {
            assert!(!source.contains('\r'));
            let mut label = None;
            tokens.retain_mut(|token| {
                if token.kind == "label" {
                    label = Some(token.content.clone());
                    return false;
                }
                if let Some(label) = label.take() {
                    token.attributes.insert("style".to_owned(), label);
                }
                true
            });
        });
    assert_eq!(
        outline(&tokenizer, "%% x\r\na <!--ref:1--> b\n\n- %% y\n  c"),
        "paragraph_open@1[x] ('a ' ref ' b') paragraph_close \
         bullet_list_open@3 list_item_open@3 paragraph_open[y] ('c') paragraph_close list_item_close bullet_list_close",
    );
}

#[test]
fn inline_content_is_rendered_apart_from_the_output() {
    let defaults = default_markdown_serializer();
    let mut nodes = defaults.nodes.clone();
    nodes.insert("heading".to_owned(), Arc::new(|state, node, _, _| {
        let inner = state.render_inline_to_string(node)?;
        state.write(&format!("| {} |", inner.replace('|', "\\|")));
        state.close_block(node);
        Ok(())
    }));
    let serializer = MarkdownSerializer::new(nodes, defaults.marks.clone(), MarkdownSerializerOptions::default());
    let doc = schema().node_from_json(&json!({"type": "doc", "content": [{"type": "blockquote", "content": [
        {"type": "paragraph", "content": [{"type": "text", "text": "a"}]},
        {"type": "heading", "content": [{"type": "text", "text": "b|c", "marks": [{"type": "strong"}]}]},
    ]}]})).unwrap();
    assert_eq!(serializer.serialize(&doc).unwrap(), "> a\n>\n> | **b\\|c** |");
}

#[test]
fn specs_are_renamed_and_ignored_when_the_type_is_missing() {
    let specs = [
        ("paragraph", ParseSpec::block("p").renamed(|name| format!("{name}aragraph"))),
        ("em", ParseSpec::mark("nothing").or_ignore(schema())),
        ("hr", ParseSpec::node("horizontal_rule").or_ignore(schema())),
        ("image", ParseSpec::node("nothing").or_ignore(schema())),
    ];
    let parser = MarkdownParser::new(
        schema().clone(), CommonMarkTokenizer::default(), specs.map(|(name, spec)| (name.to_owned(), spec)),
    ).unwrap();
    assert_eq!(parser.parse("*a*![b](c)\n\n---").unwrap().to_string(), "doc(paragraph(\"a\"), horizontal_rule)");
}
