//! Tag rules whose selector asks for ancestors, as `Element.matches` reads them.

use prosemirror_model::{DomElement, DomNode, DomParseOptions, DomParseRule, DomParser, NodeSpec, Schema};

fn element(name: &str, class: &str) -> DomElement {
    let mut element = DomElement::new(name, Vec::new());
    element.attributes.push(prosemirror_model::DomAttribute::new("class", class));
    element
}

#[test]
fn ancestors_are_matched_in_order_and_at_any_distance() {
    let around = [element("section", "a"), element("div", "b"), element("p", "c")];
    let inner = element("em", "d");
    for (selector, expected) in [
        ("em", true), ("p em", true), ("section em", true), ("section p em", true), (".a .b .c .d", true),
        ("section  div\n em", true), ("ul em, div em", true), ("[class=\"a\"] em", true),
        ("p section em", false), ("ul em", false), ("section section em", false), ("em em", false),
        ("section div", false), ("[class=\"a b\"] em", false), ("", false), (" , ", false),
    ] {
        assert_eq!(inner.matches_within(&around, selector), expected, "{selector:?}");
    }
    assert!(inner.matches("em") && !inner.matches("p em"));
    assert!(element("em", "x y").matches("[class=\"x y\"]"));
}

fn schema(rule: DomParseRule) -> Schema {
    let block = |content: &str, rule| NodeSpec {
        group: Some("block".into()), content: Some(content.into()), parse_dom: vec![rule], ..NodeSpec::default()
    };
    let nodes = [
        ("doc", NodeSpec { content: Some("block+".into()), ..NodeSpec::default() }),
        ("special", block("text*", rule)),
        ("paragraph", block("text*", DomParseRule::tag("p"))),
        ("text", NodeSpec::default()),
    ];
    Schema::from_ordered_maps(nodes.into_iter().collect(), Default::default(), None).unwrap()
}

fn names(schema: &Schema, dom: &DomNode) -> Vec<String> {
    let doc = DomParser::from_schema(schema).parse(dom, DomParseOptions::default()).unwrap();
    doc.content().children.iter().map(|node| node.type_name().to_owned()).collect()
}

#[test]
fn a_rule_takes_the_elements_under_its_ancestor() {
    let p = |text: &str| DomNode::element("p", vec![DomNode::text(text)]);
    let root = DomNode::element("div", vec![
        p("a"),
        DomNode::element("aside", vec![p("b"), DomNode::element("div", vec![p("c")])]),
        p("d"),
    ]);
    let found = names(&schema(DomParseRule::tag("aside p")), &root);
    assert_eq!(found, ["paragraph", "special", "special", "paragraph"]);
    // The element that is given to the parser counts, and one is no ancestor of itself.
    assert_eq!(names(&schema(DomParseRule::tag("div p")), &root), ["special"; 4]);
    assert_eq!(names(&schema(DomParseRule::tag("p p")), &root), ["paragraph"; 4]);
}

#[test]
fn a_rule_that_does_not_consume_and_one_with_a_content_element_keep_the_ancestors() {
    let p = |text: &str| DomNode::element("p", vec![DomNode::text(text)]);
    let nodes = |rule: DomParseRule| {
        let wrapper = NodeSpec {
            group: Some("block".into()), content: Some("block+".into()), parse_dom: vec![rule], ..NodeSpec::default()
        };
        let base = schema(DomParseRule::tag("section p"));
        let nodes = base.node_specs().add_to_end("wrapper", wrapper);
        Schema::from_ordered_maps(nodes, Default::default(), None).unwrap()
    };
    let inside = DomNode::element("section", vec![DomNode::element("ul", vec![p("a")])]);
    let root = DomNode::element("div", vec![DomNode::element("aside", vec![inside, p("b")]), p("c")]);

    let mut rule = DomParseRule::tag("aside");
    rule.content_element = Some("ul".into());
    let doc = DomParser::from_schema(&nodes(rule)).parse(&root, DomParseOptions::default()).unwrap();
    assert_eq!(doc.child(0).type_name(), "wrapper");
    assert_eq!(doc.child(0).child(0).type_name(), "special");
    assert_eq!(doc.child(1).type_name(), "paragraph");

    let mut rule = DomParseRule::tag("aside");
    rule.consuming = false;
    let doc = DomParser::from_schema(&nodes(rule)).parse(&root, DomParseOptions::default()).unwrap();
    assert_eq!(doc.child(0).child(0).type_name(), "special");
    assert_eq!(doc.child(0).child(1).type_name(), "paragraph");
}
