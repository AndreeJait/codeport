//! Transcript parser tests on synthetic fixtures (`tests/fixtures/transcripts`).

use codeport_claude::transcript::{Block, EntryKind, Options, Transcript};
use std::path::PathBuf;

fn load(name: &str) -> Transcript {
    let path: PathBuf = [
        env!("CARGO_MANIFEST_DIR"),
        "tests/fixtures/transcripts",
        name,
    ]
    .iter()
    .collect();
    Transcript::read(&path).unwrap()
}

fn uuids(t: &Transcript) -> Vec<&str> {
    t.entries.iter().map(|e| e.uuid.as_str()).collect()
}

fn blocks(t: &Transcript, uuid: &str) -> Vec<Block> {
    match &t.entries.iter().find(|e| e.uuid == uuid).unwrap().kind {
        EntryKind::User { blocks } | EntryKind::Assistant { blocks, .. } => blocks.clone(),
        EntryKind::System { .. } => Vec::new(),
    }
}

#[test]
fn basic_session() {
    let t = load("basic.jsonl");
    assert_eq!(
        t.session_id.as_deref(),
        Some("11111111-1111-4111-8111-111111111111")
    );
    assert_eq!(t.skipped_lines, 1);
    // Meta prompt and attachment hidden; streamed blocks merged per message.
    assert_eq!(uuids(&t), ["u1", "a2", "u2", "a4", "s1"]);
    assert_eq!(
        blocks(&t, "a2"),
        [
            Block::Text {
                text: "I'll add it.".into()
            },
            Block::ToolUse {
                id: "toolu_1".into(),
                name: "Bash".into(),
                input: serde_json::json!({"command": "ls"}),
            },
        ]
    );
    assert_eq!(
        blocks(&t, "a4"),
        [
            Block::Text {
                text: "Done.".into()
            },
            Block::Other {
                kind: "brand_new_block".into()
            },
        ]
    );
    assert!(matches!(
        &blocks(&t, "u2")[0],
        Block::ToolResult { content, is_error: false, .. } if content == "main.rs"
    ));
    assert!(matches!(
        &t.entries[4].kind,
        EntryKind::System { subtype: Some(s), .. } if s == "turn_duration"
    ));

    assert_eq!(t.title.as_deref(), Some("Add hello endpoint"));
    assert_eq!(t.first_prompt.as_deref(), Some("Add a hello endpoint"));
    assert_eq!(t.last_prompt.as_deref(), Some("Add a hello endpoint"));
    assert_eq!(t.message_count, 3); // 1 prompt + 2 assistant messages
    assert_eq!(t.cwd.as_deref(), Some("/srv/projects/demo"));
    assert_eq!(t.git_branch.as_deref(), Some("main"));
    assert_eq!(t.version.as_deref(), Some("2.1.340"));
    assert_eq!(t.model.as_deref(), Some("claude-test-1"));
    assert_eq!(t.permission_mode.as_deref(), Some("acceptEdits"));
    assert_eq!(t.cost_usd, Some(0.0123));
    assert_eq!(t.started_at, Some(1_796_119_200)); // 2026-12-01T10:00:00Z
    assert_eq!(t.last_activity, Some(1_796_119_207));
}

#[test]
fn parallel_tool_calls_keep_every_result() {
    let t = load("parallel.jsonl");
    assert_eq!(uuids(&t), ["u1", "a1", "r1", "r2", "a3"]);
    let calls = blocks(&t, "a1");
    assert_eq!(calls.len(), 2);
    assert!(matches!(
        &blocks(&t, "r1")[0],
        Block::ToolResult { tool_use_id, content, images: 1, .. } if tool_use_id == "t1" && content == "A"
    ));
    assert!(matches!(
        &blocks(&t, "r2")[0],
        Block::ToolResult { is_error: true, .. }
    ));
}

#[test]
fn rewind_sidechain_and_compaction() {
    let t = load("branch.jsonl");
    // The abandoned branch and the subagent record are not shown; the chain
    // continues across the compaction boundary.
    assert_eq!(uuids(&t), ["u1", "a1", "u2", "a2", "c1", "u3", "a3"]);
    assert_eq!(t.title.as_deref(), Some("My title"));
    // "<synthetic>" is not a model.
    assert_eq!(t.model.as_deref(), Some("claude-test-1"));
    assert_eq!(t.first_prompt.as_deref(), Some("First question"));
}

#[test]
fn long_tool_results_are_cut() {
    let line = serde_json::json!({
        "type": "user", "uuid": "u", "parentUuid": null,
        "message": {"role": "user", "content": [
            {"type": "tool_result", "tool_use_id": "t", "content": "x".repeat(100)}
        ]}
    })
    .to_string();
    let opts = Options {
        max_tool_result_chars: 10,
        ..Options::default()
    };
    let t = Transcript::parse_with(line.as_bytes(), opts).unwrap();
    assert!(matches!(
        &t.entries[0].kind,
        EntryKind::User { blocks } if matches!(
            &blocks[0],
            Block::ToolResult { content, truncated: true, .. } if content.len() == 10
        )
    ));
}

#[test]
fn entries_serialize_for_the_api() {
    let t = load("parallel.jsonl");
    let v = serde_json::to_value(&t.entries[1]).unwrap();
    assert_eq!(v["role"], "assistant");
    assert_eq!(v["message_id"], "msg_p");
    assert_eq!(v["blocks"][0]["type"], "tool_use");
    assert_eq!(v["blocks"][1]["input"]["file_path"], "b.txt");
}

#[test]
fn token_usage_counts_each_api_message_once() {
    let lines = [
        r#"{"type":"user","uuid":"u1","parentUuid":null,"message":{"role":"user","content":"hi"}}"#,
        // One API message split over two records (parallel tool calls) repeats its usage.
        r#"{"type":"assistant","uuid":"a1","parentUuid":"u1","message":{"id":"m1","role":"assistant","content":[{"type":"text","text":"a"}],"usage":{"input_tokens":10,"output_tokens":5,"cache_read_input_tokens":100,"cache_creation_input_tokens":7}}}"#,
        r#"{"type":"assistant","uuid":"a2","parentUuid":"a1","message":{"id":"m1","role":"assistant","content":[{"type":"text","text":"b"}],"usage":{"input_tokens":10,"output_tokens":5,"cache_read_input_tokens":100,"cache_creation_input_tokens":7}}}"#,
        r#"{"type":"assistant","uuid":"a3","parentUuid":"a2","message":{"id":"m2","role":"assistant","content":[{"type":"text","text":"c"}],"usage":{"input_tokens":1,"output_tokens":2}}}"#,
        r#"{"type":"assistant","uuid":"a4","parentUuid":"a3","message":{"role":"assistant","content":"no usage"}}"#,
    ];
    let t = codeport_claude::transcript::Transcript::parse(lines.join("\n").as_bytes()).unwrap();
    let u = t.usage;
    assert_eq!(
        (
            u.input_tokens,
            u.output_tokens,
            u.cache_read_tokens,
            u.cache_write_tokens
        ),
        (11, 7, 100, 7)
    );
}
