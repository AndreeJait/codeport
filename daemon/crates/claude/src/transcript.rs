//! Tolerant parser for Claude Code transcripts
//! (`$CLAUDE_CONFIG_DIR/projects/<cwd-slug>/<session-id>.jsonl`).
//!
//! A transcript is one JSON object per line. Conversation records (`user`,
//! `assistant`, `system`, `attachment`) form a tree through `parentUuid`; the
//! rest are metadata (`ai-title`, `cost-state`, ...) or internal bookkeeping.
//! The format is undocumented and changes between CLI versions, so this parser:
//!
//! - ignores unknown record types, block types and fields,
//! - skips lines that are not JSON objects (counted in [`Transcript::skipped_lines`]),
//! - never fails on content: the only error is an I/O error from the reader.
//!
//! The visible conversation is the branch that ends at the last record (a
//! rewind leaves the old branch in the file). Parallel tool calls also branch:
//! each call's result hangs off its own `tool_use` record, so blocks of the
//! same API message and results of included tool calls are added back.
//! See `docs/TRANSCRIPTS.md`.

use serde::Serialize;
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::io::{self, BufRead};

/// Limits applied while parsing.
#[derive(Debug, Clone, Copy)]
pub struct Options {
    /// Tool result text longer than this is cut (see [`Block::ToolResult::truncated`]).
    pub max_tool_result_chars: usize,
    /// Prompts used as titles/previews are cut to this many characters.
    pub max_preview_chars: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            max_tool_result_chars: 64 * 1024,
            max_preview_chars: 500,
        }
    }
}

/// A parsed transcript: metadata plus the visible conversation.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Transcript {
    pub session_id: Option<String>,
    /// Best title: user-set, then AI-generated, then the first prompt.
    pub title: Option<String>,
    pub first_prompt: Option<String>,
    pub last_prompt: Option<String>,
    /// Working directory of the last conversation record.
    pub cwd: Option<String>,
    pub git_branch: Option<String>,
    /// CLI version that last wrote to the transcript.
    pub version: Option<String>,
    /// Model of the last assistant message.
    pub model: Option<String>,
    pub permission_mode: Option<String>,
    /// Unix seconds of the first and last timestamped conversation record.
    pub started_at: Option<i64>,
    pub last_activity: Option<i64>,
    /// Total cost the CLI recorded (`cost-state`), if any.
    pub cost_usd: Option<f64>,
    /// Tokens of every assistant message in the file (each API message once).
    pub usage: Usage,
    /// Prompts typed by a person plus assistant messages in [`Self::entries`].
    pub message_count: usize,
    pub entries: Vec<Entry>,
    /// Lines that were not JSON objects.
    pub skipped_lines: usize,
}

/// Token counts from the assistant messages' `usage`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Usage {
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_tokens: i64,
}

/// One item of the visible conversation.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Entry {
    pub uuid: String,
    /// RFC 3339 timestamp as written by the CLI.
    pub timestamp: Option<String>,
    #[serde(flatten)]
    pub kind: EntryKind,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "role", rename_all = "snake_case")]
pub enum EntryKind {
    /// A prompt, or tool results sent back to the model.
    User { blocks: Vec<Block> },
    /// One API message; its content blocks may span several records.
    Assistant {
        message_id: Option<String>,
        model: Option<String>,
        blocks: Vec<Block>,
    },
    /// CLI notices: errors, retries, turn durations, local commands, ...
    System {
        subtype: Option<String>,
        level: Option<String>,
        content: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Block {
    Text {
        text: String,
    },
    Thinking {
        thinking: String,
    },
    ToolUse {
        id: String,
        name: String,
        input: Value,
    },
    ToolResult {
        tool_use_id: String,
        /// Text parts joined by newlines.
        content: String,
        is_error: bool,
        /// Number of images in the result (not inlined).
        images: usize,
        truncated: bool,
    },
    Image {
        media_type: Option<String>,
    },
    /// A block type this parser does not know.
    Other {
        kind: String,
    },
}

impl Transcript {
    /// Parse a transcript with default [`Options`].
    pub fn parse(reader: impl BufRead) -> io::Result<Self> {
        Self::parse_with(reader, Options::default())
    }

    /// Parse a transcript. Only I/O errors are returned; malformed content is skipped.
    pub fn parse_with(reader: impl BufRead, opts: Options) -> io::Result<Self> {
        let mut p = Parser::default();
        for line in reader.split(b'\n') {
            p.line(&line?);
        }
        Ok(p.finish(opts))
    }

    /// Parse a transcript file.
    pub fn read(path: &std::path::Path) -> io::Result<Self> {
        Self::parse(io::BufReader::new(std::fs::File::open(path)?))
    }
}

/// A conversation record kept until the visible branch is known.
struct Rec {
    uuid: String,
    parent: Option<String>,
    value: Map<String, Value>,
}

#[derive(Default)]
struct Parser {
    recs: Vec<Rec>,
    meta: Transcript,
    custom_title: Option<String>,
    ai_title: Option<String>,
    summary: Option<String>,
    /// API message ids already counted in `meta.usage` (a message split over
    /// several records repeats its usage).
    counted: std::collections::HashSet<String>,
}

fn str_field(v: &Map<String, Value>, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_owned)
}

/// Add an assistant message's token usage once per API message id.
fn count_usage(
    total: &mut Usage,
    counted: &mut std::collections::HashSet<String>,
    v: &Map<String, Value>,
) {
    if v.get("type").and_then(Value::as_str) != Some("assistant") {
        return;
    }
    let Some(msg) = v.get("message").and_then(Value::as_object) else {
        return;
    };
    let Some(u) = msg.get("usage").and_then(Value::as_object) else {
        return;
    };
    if let Some(id) = msg.get("id").and_then(Value::as_str)
        && !counted.insert(id.to_owned())
    {
        return;
    }
    let n = |k: &str| u.get(k).and_then(Value::as_i64).unwrap_or(0).max(0);
    total.input_tokens += n("input_tokens");
    total.output_tokens += n("output_tokens");
    total.cache_read_tokens += n("cache_read_input_tokens");
    total.cache_write_tokens += n("cache_creation_input_tokens");
}

impl Parser {
    fn line(&mut self, line: &[u8]) {
        if line.iter().all(u8::is_ascii_whitespace) {
            return;
        }
        let Ok(Value::Object(v)) = serde_json::from_slice::<Value>(line) else {
            self.meta.skipped_lines += 1;
            return;
        };
        let m = &mut self.meta;
        if m.session_id.is_none() {
            m.session_id = str_field(&v, "sessionId");
        }
        match v.get("type").and_then(Value::as_str).unwrap_or_default() {
            "user" | "assistant" | "system" | "attachment" => {
                let Some(uuid) = str_field(&v, "uuid") else {
                    return;
                };
                count_usage(&mut m.usage, &mut self.counted, &v);
                if v.get("isSidechain").and_then(Value::as_bool) == Some(true) {
                    return; // subagent traffic; shown separately, if ever
                }
                if let Some(ts) = v.get("timestamp").and_then(Value::as_str) {
                    if let Some(t) = parse_rfc3339(ts) {
                        m.started_at = Some(m.started_at.map_or(t, |s| s.min(t)));
                        m.last_activity = Some(m.last_activity.map_or(t, |s| s.max(t)));
                    }
                }
                for (field, key) in [
                    (&mut m.cwd, "cwd"),
                    (&mut m.git_branch, "gitBranch"),
                    (&mut m.version, "version"),
                ] {
                    if let Some(s) = str_field(&v, key) {
                        *field = Some(s);
                    }
                }
                // After compaction the chain continues through logicalParentUuid.
                let parent =
                    str_field(&v, "parentUuid").or_else(|| str_field(&v, "logicalParentUuid"));
                self.recs.push(Rec {
                    uuid,
                    parent,
                    value: v,
                });
            }
            "ai-title" => self.ai_title = str_field(&v, "aiTitle").or(self.ai_title.take()),
            "custom-title" => {
                self.custom_title = str_field(&v, "customTitle").or(self.custom_title.take());
            }
            "summary" => self.summary = str_field(&v, "summary").or(self.summary.take()),
            "last-prompt" => m.last_prompt = str_field(&v, "lastPrompt").or(m.last_prompt.take()),
            "permission-mode" => {
                m.permission_mode = str_field(&v, "permissionMode").or(m.permission_mode.take());
            }
            "cost-state" => {
                if let Some(c) = v.get("totalCostUSD").and_then(Value::as_f64) {
                    m.cost_usd = Some(c);
                }
            }
            _ => {} // unknown or internal record: ignored
        }
    }

    fn finish(self, opts: Options) -> Transcript {
        let Parser {
            recs,
            mut meta,
            custom_title,
            ai_title,
            summary,
            counted: _,
        } = self;

        let included = visible_branch(&recs);
        let mut entries: Vec<Entry> = Vec::new();
        for (i, rec) in recs.iter().enumerate() {
            if !included.contains(&i) {
                continue;
            }
            let v = &rec.value;
            let timestamp = str_field(v, "timestamp");
            let kind = match v.get("type").and_then(Value::as_str) {
                Some("user") => {
                    if v.get("isMeta").and_then(Value::as_bool) == Some(true) {
                        continue; // injected context, not typed by anyone
                    }
                    let blocks = message_blocks(v, opts);
                    if blocks.is_empty() {
                        continue;
                    }
                    EntryKind::User { blocks }
                }
                Some("assistant") => {
                    let msg = v.get("message").and_then(Value::as_object);
                    let message_id = msg.and_then(|m| str_field(m, "id"));
                    let model = msg
                        .and_then(|m| str_field(m, "model"))
                        .filter(|m| !m.starts_with('<'));
                    let blocks = message_blocks(v, opts);
                    // Streaming writes one record per content block: merge them.
                    if let Some(Entry {
                        kind:
                            EntryKind::Assistant {
                                message_id: Some(prev),
                                blocks: prev_blocks,
                                ..
                            },
                        ..
                    }) = entries.last_mut()
                    {
                        if message_id.as_deref() == Some(prev.as_str()) {
                            prev_blocks.extend(blocks);
                            continue;
                        }
                    }
                    if blocks.is_empty() {
                        continue; // e.g. only redacted thinking
                    }
                    if model.is_some() {
                        meta.model.clone_from(&model);
                    }
                    EntryKind::Assistant {
                        message_id,
                        model,
                        blocks,
                    }
                }
                Some("system") => EntryKind::System {
                    subtype: str_field(v, "subtype"),
                    level: str_field(v, "level"),
                    content: str_field(v, "content"),
                },
                _ => continue, // attachments only link the chain
            };
            entries.push(Entry {
                uuid: rec.uuid.clone(),
                timestamp,
                kind,
            });
        }

        let prompts = entries.iter().filter_map(prompt_text);
        meta.message_count = entries
            .iter()
            .filter(|e| prompt_text(e).is_some() || matches!(e.kind, EntryKind::Assistant { .. }))
            .count();
        let first = prompts
            .clone()
            .find(|t| !t.starts_with('<'))
            .or_else(|| prompts.clone().next());
        meta.first_prompt = first.map(|t| preview(t, opts.max_preview_chars));
        meta.last_prompt = meta
            .last_prompt
            .map(|t| preview(&t, opts.max_preview_chars));
        meta.title = [custom_title, ai_title, summary]
            .into_iter()
            .flatten()
            .map(|t| t.trim().to_owned())
            .find(|t| !t.is_empty())
            .or_else(|| meta.first_prompt.as_deref().map(|t| preview(t, 80)));
        meta.entries = entries;
        meta
    }
}

/// Indexes of the records on the visible branch (see the module docs).
fn visible_branch(recs: &[Rec]) -> HashSet<usize> {
    let by_uuid: HashMap<&str, usize> = recs
        .iter()
        .enumerate()
        .map(|(i, r)| (r.uuid.as_str(), i))
        .collect();
    let mut included = HashSet::new();
    let mut cur = recs.len().checked_sub(1);
    while let Some(i) = cur {
        if !included.insert(i) {
            break; // cycle guard
        }
        cur = recs[i]
            .parent
            .as_deref()
            .and_then(|p| by_uuid.get(p).copied());
    }

    let kind = |r: &Rec| {
        r.value
            .get("type")
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    let message_id = |r: &Rec| {
        r.value
            .get("message")
            .and_then(|m| m.get("id"))
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    let blocks = |r: &Rec| {
        r.value
            .get("message")
            .and_then(|m| m.get("content"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };

    // Other blocks of an included assistant message (parallel tool calls).
    let ids: HashSet<String> = included
        .iter()
        .filter(|&&i| kind(&recs[i]).as_deref() == Some("assistant"))
        .filter_map(|&i| message_id(&recs[i]))
        .collect();
    for (i, r) in recs.iter().enumerate() {
        if kind(r).as_deref() == Some("assistant")
            && message_id(r).is_some_and(|m| ids.contains(&m))
        {
            included.insert(i);
        }
    }
    // Results of included tool calls.
    let tool_ids: HashSet<String> = included
        .iter()
        .filter(|&&i| kind(&recs[i]).as_deref() == Some("assistant"))
        .flat_map(|&i| blocks(&recs[i]))
        .filter(|b| b.get("type").and_then(Value::as_str) == Some("tool_use"))
        .filter_map(|b| b.get("id").and_then(Value::as_str).map(str::to_owned))
        .collect();
    for (i, r) in recs.iter().enumerate() {
        if kind(r).as_deref() == Some("user")
            && blocks(r).iter().any(|b| {
                b.get("type").and_then(Value::as_str) == Some("tool_result")
                    && b.get("tool_use_id")
                        .and_then(Value::as_str)
                        .is_some_and(|id| tool_ids.contains(id))
            })
        {
            included.insert(i);
        }
    }
    included
}

fn message_blocks(v: &Map<String, Value>, opts: Options) -> Vec<Block> {
    match v.get("message").and_then(|m| m.get("content")) {
        Some(Value::String(s)) if !s.trim().is_empty() => vec![Block::Text { text: s.clone() }],
        Some(Value::Array(items)) => items.iter().filter_map(|b| block(b, opts)).collect(),
        _ => Vec::new(),
    }
}

fn block(b: &Value, opts: Options) -> Option<Block> {
    let o = b.as_object()?;
    let kind = o.get("type").and_then(Value::as_str).unwrap_or_default();
    Some(match kind {
        "text" => Block::Text {
            text: str_field(o, "text")?,
        },
        // Thinking is often stored redacted (empty text plus a signature).
        "thinking" => Block::Thinking {
            thinking: str_field(o, "thinking").filter(|t| !t.trim().is_empty())?,
        },
        "redacted_thinking" => return None,
        "tool_use" | "server_tool_use" => Block::ToolUse {
            id: str_field(o, "id").unwrap_or_default(),
            name: str_field(o, "name").unwrap_or_default(),
            input: o.get("input").cloned().unwrap_or(Value::Null),
        },
        "tool_result" => {
            let (mut text, mut images) = (String::new(), 0);
            match o.get("content") {
                Some(Value::String(s)) => text.push_str(s),
                Some(Value::Array(parts)) => {
                    for p in parts {
                        match p.get("type").and_then(Value::as_str) {
                            Some("text") => {
                                if !text.is_empty() {
                                    text.push('\n');
                                }
                                text.push_str(p.get("text").and_then(Value::as_str).unwrap_or(""));
                            }
                            Some("image") => images += 1,
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
            let truncated = cut(&mut text, opts.max_tool_result_chars);
            Block::ToolResult {
                tool_use_id: str_field(o, "tool_use_id").unwrap_or_default(),
                content: text,
                is_error: o.get("is_error").and_then(Value::as_bool).unwrap_or(false),
                images,
                truncated,
            }
        }
        "image" => Block::Image {
            media_type: o
                .get("source")
                .and_then(|s| s.get("media_type"))
                .and_then(Value::as_str)
                .map(str::to_owned),
        },
        other => Block::Other {
            kind: other.to_owned(),
        },
    })
}

/// The text of a prompt typed by a person (not a tool result).
fn prompt_text(e: &Entry) -> Option<&str> {
    let EntryKind::User { blocks } = &e.kind else {
        return None;
    };
    blocks.iter().find_map(|b| match b {
        Block::Text { text } if !text.trim().is_empty() => Some(text.trim()),
        _ => None,
    })
}

/// Cut `s` to at most `max` characters. Returns whether it was cut.
fn cut(s: &mut String, max: usize) -> bool {
    match s.char_indices().nth(max) {
        Some((i, _)) => {
            s.truncate(i);
            true
        }
        None => false,
    }
}

fn preview(s: &str, max: usize) -> String {
    let mut s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if cut(&mut s, max) {
        s.push('…');
    }
    s
}

/// Parse an RFC 3339 timestamp (`2026-12-09T17:59:38.232Z`, offsets allowed)
/// into unix seconds.
pub fn parse_rfc3339(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || !matches!(b[10], b'T' | b't' | b' ') {
        return None;
    }
    let num = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (y, mo, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (h, mi, sec) = (num(11..13)?, num(14..16)?, num(17..19)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || sec > 60 {
        return None;
    }
    // Skip fractional seconds, then read the offset.
    let mut rest = &s[19..];
    if let Some(r) = rest.strip_prefix('.') {
        rest = r.trim_start_matches(|c: char| c.is_ascii_digit());
    }
    let offset = match rest {
        "Z" | "z" => 0,
        _ if rest.len() == 6 && matches!(&rest[..1], "+" | "-") && &rest[3..4] == ":" => {
            let sign = if rest.starts_with('-') { -1 } else { 1 };
            sign * (rest[1..3].parse::<i64>().ok()? * 3600 + rest[4..6].parse::<i64>().ok()? * 60)
        }
        _ => return None,
    };
    // Days from civil (Howard Hinnant).
    let y = if mo <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (mo + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + h * 3600 + mi * 60 + sec - offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc3339() {
        assert_eq!(parse_rfc3339("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            parse_rfc3339("2026-12-09T17:59:38.232Z"),
            Some(1_796_839_178)
        );
        assert_eq!(
            parse_rfc3339("2026-12-10T00:59:38+07:00"),
            Some(1_796_839_178)
        );
        assert_eq!(
            parse_rfc3339("2000-02-29T12:00:00.5-01:30"),
            Some(951_831_000)
        );
        assert_eq!(parse_rfc3339("yesterday"), None);
        assert_eq!(parse_rfc3339("2026-13-01T00:00:00Z"), None);
        assert_eq!(parse_rfc3339("2026-12-09T17:59:38"), None);
    }

    #[test]
    fn cut_respects_char_boundaries() {
        let mut s = "héllo".to_owned();
        assert!(cut(&mut s, 2));
        assert_eq!(s, "hé");
        assert!(!cut(&mut s, 10));
        assert_eq!(preview("a\n  b   c", 3), "a b…");
    }

    #[test]
    fn garbage_never_fails() {
        let input = b"\n{not json\n[1,2]\n\"str\"\n{}\n{\"type\":\"user\"}\n{\"type\":\"assistant\",\"uuid\":\"u\",\"message\":7}\n";
        let t = Transcript::parse(&input[..]).unwrap();
        assert_eq!(t.skipped_lines, 3);
        assert!(t.entries.is_empty());
        assert_eq!(t.title, None);
    }
}
