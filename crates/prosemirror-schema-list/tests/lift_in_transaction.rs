use prosemirror_schema_list::lift_list_item_in;
use prosemirror_state::{Selection, Transaction};
use prosemirror_test_builder::test_schema;
use serde_json::{json, Value};

fn node(kind: &str, content: Vec<Value>) -> Value {
    json!({ "type": kind, "content": content })
}

fn p(text: &str) -> Value {
    node("paragraph", vec![json!({ "type": "text", "text": text })])
}

// Expected values from prosemirror-schema-list 1.5.1 on a state that shares its transaction.
#[test]
fn maps_through_earlier_steps_and_keeps_those_of_a_failed_lift() {
    let schema = test_schema();
    let doc = |content| schema.node_from_json(&node("doc", content)).unwrap();
    let items = vec![node("list_item", vec![p("a")]), node("list_item", vec![p("b")])];
    let mut tr = Transaction::new(doc(vec![p("x"), node("bullet_list", items)]), Selection::text(6, 11));
    tr.insert(0, doc(vec![p("new")]).content().clone());
    assert!(!lift_list_item_in(&mut tr, "list_item", true));
    assert_eq!(tr.steps().len(), 2);
    let merged = node("bullet_list", vec![node("list_item", vec![p("a"), p("b")])]);
    assert_eq!(tr.doc(), &doc(vec![p("new"), p("x"), merged]));
}
