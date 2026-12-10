//! Parse transcripts and print counts (no content). Usage:
//! `cargo run -p codeport-claude --example transcript_stats -- <file.jsonl>...`

use codeport_claude::transcript::Transcript;

fn main() {
    for path in std::env::args().skip(1) {
        let start = std::time::Instant::now();
        match Transcript::read(path.as_ref()) {
            Ok(t) => println!(
                "entries={} messages={} skipped={} title={} model={} cost={:?} span={:?}s in {:?}",
                t.entries.len(),
                t.message_count,
                t.skipped_lines,
                t.title.is_some(),
                t.model.is_some(),
                t.cost_usd,
                t.last_activity.zip(t.started_at).map(|(l, s)| l - s),
                start.elapsed(),
            ),
            Err(e) => println!("error: {e}"),
        }
    }
}
