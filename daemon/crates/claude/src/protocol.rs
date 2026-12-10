//! The CLI's stream-json protocol (`claude -p --input-format stream-json
//! --output-format stream-json`), as verified in `docs/SPIKE.md` §2–3.
//!
//! This module is pure: it builds arguments and messages and classifies
//! output lines. Process management lives in the daemon.

use serde::Serialize;
use serde_json::{Value, json};

/// Permission modes the CLI accepts (`--permission-mode`).
pub const PERMISSION_MODES: &[&str] = &[
    "acceptEdits",
    "auto",
    "bypassPermissions",
    "manual",
    "dontAsk",
    "plan",
];

/// Map a stored permission mode to the CLI's name (`default` is the old
/// name of `manual`). `None` for unknown modes.
pub fn cli_permission_mode(mode: &str) -> Option<&'static str> {
    let mode = if mode == "default" { "manual" } else { mode };
    PERMISSION_MODES.iter().copied().find(|m| *m == mode)
}

/// How to start a session.
#[derive(Debug, Clone, Default)]
pub struct Launch {
    /// New session with this id (`--session-id`), or resume it (`--resume`).
    pub session_id: String,
    pub resume: bool,
    /// A `--permission-mode` value from [`PERMISSION_MODES`].
    pub permission_mode: String,
    pub model: Option<String>,
    pub max_budget_usd: Option<f64>,
    /// Extra settings passed inline with `--settings` (ask/deny rules, ...).
    pub settings: Option<Value>,
}

/// Arguments for `claude` (without the program name).
pub fn args(l: &Launch) -> Vec<String> {
    let mut a: Vec<String> = [
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--include-partial-messages",
        "--verbose",
        "--replay-user-messages",
        // Mandatory: without it permission prompts are silently denied.
        "--permission-prompt-tool",
        "stdio",
    ]
    .map(str::to_owned)
    .to_vec();
    a.push("--permission-mode".into());
    a.push(l.permission_mode.clone());
    a.push(if l.resume { "--resume" } else { "--session-id" }.into());
    a.push(l.session_id.clone());
    if let Some(m) = &l.model {
        a.push("--model".into());
        a.push(m.clone());
    }
    if let Some(b) = l.max_budget_usd {
        a.push("--max-budget-usd".into());
        a.push(format!("{b:.2}"));
    }
    if let Some(s) = &l.settings {
        a.push("--settings".into());
        a.push(s.to_string());
    }
    a
}

/// Settings for a workspace: rules that always ask or deny, and commit attribution.
pub fn settings(ask: &[String], deny: &[String], allow_bash: bool, attribution: bool) -> Value {
    let mut deny = deny.to_vec();
    if !allow_bash {
        deny.push("Bash".into());
    }
    json!({
        "permissions": {"ask": ask, "deny": deny},
        "includeCoAuthoredBy": attribution,
    })
}

/// First message on stdin.
pub fn initialize(request_id: &str) -> Value {
    json!({"type": "control_request", "request_id": request_id,
           "request": {"subtype": "initialize", "hooks": null}})
}

/// A prompt.
pub fn user_message(text: &str) -> Value {
    json!({"type": "user", "session_id": "", "parent_tool_use_id": null,
           "message": {"role": "user", "content": text}})
}

/// Stop the current turn (the process stays up).
pub fn interrupt(request_id: &str) -> Value {
    json!({"type": "control_request", "request_id": request_id,
           "request": {"subtype": "interrupt"}})
}

/// Answer a `can_use_tool` request.
pub fn permission_answer(request_id: &str, decision: &Decision) -> Value {
    let response = match decision {
        Decision::Allow { updated_input } => {
            json!({"behavior": "allow", "updatedInput": updated_input})
        }
        Decision::Deny { message } => json!({"behavior": "deny", "message": message}),
    };
    json!({"type": "control_response",
           "response": {"subtype": "success", "request_id": request_id, "response": response}})
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub enum Decision {
    /// Run the tool with this input (normally the requested input unchanged).
    Allow { updated_input: Value },
    /// Refuse; the message is shown to the model.
    Deny { message: String },
}

/// A permission prompt from the CLI.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PermissionRequest {
    pub request_id: String,
    pub tool_name: String,
    pub display_name: Option<String>,
    pub input: Value,
    pub description: Option<String>,
    pub decision_reason: Option<String>,
    pub tool_use_id: Option<String>,
    pub suggestions: Value,
}

/// What an output line means to the session manager. Everything else is
/// forwarded to clients untouched.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// `system/init`: sent at the start of every turn.
    Init {
        session_id: Option<String>,
        model: Option<String>,
        permission_mode: Option<String>,
    },
    /// `control_request/can_use_tool`.
    Permission(PermissionRequest),
    /// The CLI withdrew a pending prompt (`control_cancel_request`).
    PermissionCancelled {
        request_id: String,
    },
    /// A prompt echoed back (`--replay-user-messages`, `isReplay: true`): it
    /// was accepted, and `uuid` is its id in the transcript.
    UserEcho {
        uuid: Option<String>,
        text: Option<String>,
    },
    /// End of a turn.
    Result {
        is_error: bool,
        subtype: Option<String>,
        cost_usd: Option<f64>,
    },
    Other,
}

fn s(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(Value::as_str).map(str::to_owned)
}

/// Classify one output message.
pub fn classify(v: &Value) -> Event {
    match (
        v.get("type").and_then(Value::as_str),
        v.get("subtype").and_then(Value::as_str),
    ) {
        (Some("system"), Some("init")) => Event::Init {
            session_id: s(v, "session_id"),
            model: s(v, "model"),
            permission_mode: s(v, "permissionMode"),
        },
        (Some("control_request"), _) => {
            let req = v.get("request").unwrap_or(&Value::Null);
            match (
                req.get("subtype").and_then(Value::as_str),
                s(v, "request_id"),
            ) {
                (Some("can_use_tool"), Some(request_id)) => Event::Permission(PermissionRequest {
                    request_id,
                    tool_name: s(req, "tool_name").unwrap_or_default(),
                    display_name: s(req, "display_name"),
                    input: req.get("input").cloned().unwrap_or(Value::Null),
                    description: s(req, "description"),
                    decision_reason: s(req, "decision_reason"),
                    tool_use_id: s(req, "tool_use_id"),
                    suggestions: req
                        .get("permission_suggestions")
                        .cloned()
                        .unwrap_or(Value::Null),
                }),
                _ => Event::Other,
            }
        }
        (Some("control_cancel_request"), _) => match s(v, "request_id") {
            Some(request_id) => Event::PermissionCancelled { request_id },
            None => Event::Other,
        },
        // --replay-user-messages echoes accepted prompts with `isReplay: true`;
        // other user messages (tool results, "[Request interrupted by user]")
        // are not echoes.
        (Some("user"), _) if v.get("isReplay").and_then(Value::as_bool) == Some(true) => {
            let text = match v.get("message").and_then(|m| m.get("content")) {
                Some(Value::String(t)) => Some(t.clone()),
                Some(Value::Array(blocks)) => blocks.iter().find_map(|b| s(b, "text")),
                _ => None,
            };
            Event::UserEcho {
                uuid: s(v, "uuid"),
                text,
            }
        }
        (Some("result"), subtype) => Event::Result {
            is_error: v.get("is_error").and_then(Value::as_bool).unwrap_or(false),
            subtype: subtype.map(str::to_owned),
            cost_usd: v.get("total_cost_usd").and_then(Value::as_f64),
        },
        _ => Event::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes() {
        assert_eq!(cli_permission_mode("default"), Some("manual"));
        assert_eq!(cli_permission_mode("acceptEdits"), Some("acceptEdits"));
        assert_eq!(cli_permission_mode("yolo"), None);
    }

    #[test]
    fn launch_args() {
        let a = args(&Launch {
            session_id: "abc".into(),
            resume: true,
            permission_mode: "acceptEdits".into(),
            model: Some("sonnet".into()),
            max_budget_usd: Some(1.5),
            settings: Some(settings(&["Bash(rm *)".into()], &[], false, false)),
        });
        let joined = a.join(" ");
        assert!(joined.contains("--permission-prompt-tool stdio"));
        assert!(joined.contains("--permission-mode acceptEdits"));
        assert!(joined.contains("--resume abc"));
        assert!(joined.contains("--model sonnet"));
        assert!(joined.contains("--max-budget-usd 1.50"));
        let settings: Value = serde_json::from_str(a.last().unwrap()).unwrap();
        assert_eq!(settings["permissions"]["ask"][0], "Bash(rm *)");
        assert_eq!(settings["permissions"]["deny"][0], "Bash");
        assert_eq!(settings["includeCoAuthoredBy"], false);
        assert!(!args(&Launch::default()).contains(&"--resume".to_owned()));
    }

    #[test]
    fn answers() {
        let allow = permission_answer(
            "r1",
            &Decision::Allow {
                updated_input: json!({"command": "ls"}),
            },
        );
        assert_eq!(allow["response"]["request_id"], "r1");
        assert_eq!(allow["response"]["response"]["behavior"], "allow");
        assert_eq!(
            allow["response"]["response"]["updatedInput"]["command"],
            "ls"
        );
        let deny = permission_answer(
            "r2",
            &Decision::Deny {
                message: "no".into(),
            },
        );
        assert_eq!(deny["response"]["response"]["message"], "no");
    }

    #[test]
    fn classify_lines() {
        let perm = json!({"type": "control_request", "request_id": "q",
            "request": {"subtype": "can_use_tool", "tool_name": "Bash", "input": {"command": "rm x"},
                        "permission_suggestions": [{"type": "addRules"}]}});
        match classify(&perm) {
            Event::Permission(p) => {
                assert_eq!((p.request_id.as_str(), p.tool_name.as_str()), ("q", "Bash"));
                assert_eq!(p.input["command"], "rm x");
            }
            e => panic!("{e:?}"),
        }
        assert_eq!(
            classify(
                &json!({"type": "result", "subtype": "success", "is_error": false, "total_cost_usd": 0.5})
            ),
            Event::Result {
                is_error: false,
                subtype: Some("success".into()),
                cost_usd: Some(0.5)
            }
        );
        assert_eq!(
            classify(
                &json!({"type": "user", "uuid": "u", "isReplay": true, "message": {"content": "hi"}})
            ),
            Event::UserEcho {
                uuid: Some("u".into()),
                text: Some("hi".into())
            }
        );
        assert_eq!(
            classify(&json!({"type": "user", "message": {"content": [{"type": "tool_result"}]}})),
            Event::Other
        );
        assert_eq!(
            classify(
                &json!({"type": "user", "uuid": "m", "message": {"content": "[Request interrupted by user]"}})
            ),
            Event::Other
        );
        assert!(matches!(
            classify(&json!({"type": "system", "subtype": "init", "session_id": "s"})),
            Event::Init {
                session_id: Some(_),
                ..
            }
        ));
        assert_eq!(classify(&json!({"type": "stream_event"})), Event::Other);
        assert_eq!(classify(&json!("weird")), Event::Other);
    }
}
