#!/bin/sh
# Test stand-in for the claude CLI: just enough stream-json for the daemon tests.
sid=""
while [ $# -gt 0 ]; do
  case "$1" in --session-id|--resume) sid="$2"; shift;; esac
  shift
done
echo "fake claude ready" >&2
n=0
while IFS= read -r line; do
  case "$line" in
    *'"subtype":"initialize"'*)
      echo '{"type":"control_response","response":{"subtype":"success","request_id":"init"}}';;
    *'"type":"user"'*)
      n=$((n + 1))
      text=$(printf '%s' "$line" | sed -n 's/.*"content":"\([^"]*\)".*/\1/p')
      echo "{\"type\":\"user\",\"uuid\":\"echo-$n\",\"isReplay\":true,\"message\":{\"role\":\"user\",\"content\":\"$text\"}}"
      echo "{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"$sid\",\"model\":\"fake-model\"}"
      case "$line" in
        *ask-permission*)
          echo '{"type":"control_request","request_id":"perm-1","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"rm x"}}}';;
        *hang*) ;;
        *)
          echo 'not json'
          echo '{"type":"assistant","message":{"content":[{"type":"text","text":"hi"}]}}'
          echo '{"type":"result","subtype":"success","is_error":false,"total_cost_usd":0.01}';;
      esac;;
    *'"type":"control_response"'*)
      echo '{"type":"result","subtype":"success","is_error":false}';;
    *'"subtype":"interrupt"'*)
      echo '{"type":"user","uuid":"marker","message":{"role":"user","content":[{"type":"text","text":"[Request interrupted by user]"}]}}'
      echo '{"type":"result","subtype":"error_during_execution","is_error":true}';;
  esac
done
