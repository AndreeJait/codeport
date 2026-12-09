//! The protocol classifier on recorded CLI sessions (`tests/fixtures/stream`,
//! sanitized P0 spike recordings; each line is a message plus `_dir`).

use codeport_claude::protocol::{Event, classify};
use serde_json::Value;

fn messages(name: &str) -> Vec<Value> {
    let path = format!(
        "{}/tests/fixtures/stream/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .filter(|m| m["_dir"] == "out")
        .collect()
}

#[derive(Default, Debug)]
struct Counts {
    init: usize,
    permission: usize,
    results: usize,
    errors: usize,
    echoes: usize,
}

fn count(name: &str) -> Counts {
    let mut c = Counts::default();
    for m in messages(name) {
        match classify(&m) {
            Event::Init { session_id, .. } => {
                assert!(session_id.is_some());
                c.init += 1;
            }
            Event::Permission(p) => {
                assert!(!p.request_id.is_empty() && !p.tool_name.is_empty());
                assert!(p.input.is_object());
                c.permission += 1;
            }
            Event::Result { is_error, .. } => {
                c.results += 1;
                c.errors += usize::from(is_error);
            }
            Event::UserEcho { .. } => c.echoes += 1,
            Event::PermissionCancelled { .. } | Event::Other => {}
        }
    }
    c
}

#[test]
fn recorded_sessions() {
    // Without --permission-prompt-tool stdio nothing is asked (the spike's bug).
    let c = count("01-acceptedits-no-prompt-tool.jsonl");
    assert_eq!((c.init, c.permission, c.results, c.errors), (4, 0, 4, 1));
    // acceptEdits + stdio: the Bash command asks.
    let c = count("02-acceptedits-stdio.jsonl");
    assert_eq!((c.permission, c.results, c.errors), (1, 4, 1));
    // manual mode asks for edits too.
    let c = count("03-manual-mode.jsonl");
    assert_eq!((c.permission, c.results), (5, 4));
    // ask rules make rm prompt even in acceptEdits.
    let c = count("04-acceptedits-ask-rules.jsonl");
    assert_eq!((c.permission, c.results, c.errors), (2, 4, 1));
    // Recordings predate --replay-user-messages; the one "echo" is the CLI's
    // own "[Request interrupted by user]" marker after the interrupt.
    assert_eq!(c.echoes, 1);
}
