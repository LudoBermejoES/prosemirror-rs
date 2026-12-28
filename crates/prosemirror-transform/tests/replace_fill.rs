//! Deletions that end in a node whose required first child has to be filled in.

use prosemirror_model::{NodeSpec, Schema};
use prosemirror_transform::Transform;
use serde_json::{json, Value};

fn item(text: &str, nested: Option<Value>) -> Value {
    let paragraph = match text {
        "" => json!({"type": "paragraph"}),
        text => json!({"type": "paragraph", "content": [{"type": "text", "text": text}]}),
    };
    let content: Vec<Value> = [paragraph].into_iter().chain(nested).collect();
    json!({"type": "item", "content": content})
}

fn list(items: Vec<Value>) -> Value {
    json!({"type": "list", "content": items})
}

/// The results are those of prosemirror-transform 1.12.2.
#[test]
fn fills_the_first_child_before_a_nested_list() {
    let spec = |content: &str, group: Option<&str>| NodeSpec {
        content: Some(content.into()),
        group: group.map(Into::into),
        ..NodeSpec::default()
    };
    let schema = Schema::new(vec![
        ("doc".into(), spec("block+", None)),
        ("paragraph".into(), spec("text*", Some("block"))),
        ("list".into(), spec("item+", Some("block"))),
        ("item".into(), spec("paragraph block*", None)),
        ("text".into(), NodeSpec::default()),
    ], Vec::new());
    let doc = |text: &str, nested: &str| {
        let items = vec![item(text, Some(list(vec![item(nested, None)]))), item("", None)];
        schema.node_from_json(&json!({"type": "doc", "content": [list(items)]})).unwrap()
    };
    for (from, to, left) in [(1, 8, "deep"), (0, 11, "p")] {
        let mut transform = Transform::new(doc("a", "deep"));
        transform.delete(from, to);
        assert_eq!(transform.doc, doc("", left), "{from}..{to}");
    }
}
