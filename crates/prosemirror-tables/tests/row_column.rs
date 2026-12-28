//! The upstream row and column groups in prosemirror-tables@1.8.5/test/commands.test.ts.

use std::sync::OnceLock;

use prosemirror_model::{AttributeSpec, Schema};
use prosemirror_schema_basic::{marks, nodes};
use prosemirror_state::{EditorState, EditorStateConfig, Selection};
use prosemirror_tables::commands::TableEdit;
use prosemirror_tables::{table_nodes, TableNodesOptions};
use serde_json::{json, Value};

fn verify_case(index: usize) {
    static CASES: OnceLock<Value> = OnceLock::new();
    static SCHEMA: OnceLock<Schema> = OnceLock::new();
    let cases = CASES.get_or_init(|| serde_json::from_str(include_str!("row_column_cases.json")).unwrap());
    let schema = SCHEMA.get_or_init(|| {
        let mut kinds = nodes();
        kinds.extend(table_nodes(TableNodesOptions {
            cell_attributes: [("test".into(), AttributeSpec::with_default(json!("default")))].into(),
            ..Default::default()
        }));
        Schema::new(kinds, marks())
    });
    let case = &cases[index];
    let source = schema.node_from_json(&case["doc"]).unwrap();
    let selection = &case["selection"];
    let cell_selection = selection["type"] == "cell";
    let edit = match case["group"].as_str().unwrap() {
        "addColumnBefore" => TableEdit::AddColumnBefore,
        "addColumnAfter" => TableEdit::AddColumnAfter,
        "deleteColumn" => TableEdit::DeleteColumns,
        "addRowBefore" => TableEdit::AddRowBefore,
        "addRowAfter" => TableEdit::AddRowAfter,
        "deleteRow" => TableEdit::DeleteRows,
        name => panic!("unknown upstream table edit {name}"),
    };
    let editor_selection = if cell_selection {
        let anchor = selection["anchor"].as_u64().unwrap() as usize;
        let head = selection["head"].as_u64().unwrap() as usize;
        Selection::cell(&source, anchor, head).unwrap()
    } else {
        serde_json::from_value(selection.clone()).unwrap()
    };
    let state = EditorState::create(EditorStateConfig {
        schema: schema.clone(),
        doc: Some(source),
        selection: Some(editor_selection),
        plugins: Vec::new(),
        stored_marks: None,
    });
    let mut transaction = None;
    let handled = edit.run(&state, Some(&mut |tr| transaction = Some(tr)));
    let label = format!("{} / {}", case["group"], case["title"]);
    if case["expected"].is_null() {
        assert!(!handled, "{label}");
    } else {
        assert!(handled, "{label}");
        let expected = schema.node_from_json(&case["expected"]).unwrap();
        assert_eq!(state.apply(&transaction.unwrap()).doc, expected, "{label}");
    }
}

include!("row_column_cases.in");

#[test]
fn edits_columns_of_a_table_with_missing_cells() {
    let mut kinds = nodes();
    kinds.extend(table_nodes(TableNodesOptions::default()));
    let schema = Schema::new(kinds, marks());
    let cell = json!({"type":"table_cell","content":[{"type":"paragraph"}]});
    let row = |cells: usize| json!({"type":"table_row","content":vec![cell.clone(); cells]});
    let table = json!({"type":"table","content":[row(3), row(1), row(4)]});
    // Rows of 3, 1 and 4 cells, and what prosemirror-tables leaves with the third one selected.
    for (edit, expected) in [
        (TableEdit::AddColumnBefore, [4, 1, 4]),
        (TableEdit::DeleteColumns, [2, 1, 4]),
    ] {
        let state = EditorState::create(EditorStateConfig {
            schema: schema.clone(),
            doc: Some(schema.node_from_json(&json!({"type":"doc","content":[table]})).unwrap()),
            selection: Some(Selection::cursor(12)),
            plugins: Vec::new(),
            stored_marks: None,
        });
        let mut made = None;
        assert!(edit.run(&state, Some(&mut |tr| made = Some(tr))));
        let rows: Vec<_> = made.unwrap().doc().child(0).content().children.iter().map(|row| row.child_count()).collect();
        assert_eq!(rows, expected, "{edit:?}");
    }
}
