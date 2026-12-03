#!/usr/bin/env bash
# Reports a role label to the hand-off events server (tools/handoff-events),
# which starts the ChatGPT-side role through MCP Events. No AI is involved and
# no secret is used: the job proves itself with its GitHub OIDC token, which
# the server checks against GitHub's signing keys.
#
# Env: EVENTS_URL, ROLE (e.g. role:impl), NUMBER, KIND (issue | pull_request;
#      optional), TITLE (optional), EVENTS_AUDIENCE (optional),
#      ACTIONS_ID_TOKEN_REQUEST_URL and ACTIONS_ID_TOKEN_REQUEST_TOKEN (set by
#      Actions for jobs with `id-token: write`).
set -euo pipefail
: "${EVENTS_URL:?}" "${ROLE:?}" "${NUMBER:?}"

# Only the ChatGPT-side roles are started by an event. The Claude-side roles
# start on the label itself. The PM looks for its labels; documentation is
# dispatched separately to docs-agent.yml.
case "$ROLE" in
  role:impl | role:review) ;;
  *)
    echo "no event for $ROLE"
    exit 0
    ;;
esac
[[ "$NUMBER" =~ ^[1-9][0-9]*$ ]] || { echo "NUMBER must be a positive integer" >&2; exit 2; }
: "${ACTIONS_ID_TOKEN_REQUEST_URL:?the job needs the permission id-token: write}" "${ACTIONS_ID_TOKEN_REQUEST_TOKEN:?}"

audience="${EVENTS_AUDIENCE:-openut-handoff-events}"
token=$(curl -fsS --retry 3 --max-time 20 \
  -H "Authorization: Bearer $ACTIONS_ID_TOKEN_REQUEST_TOKEN" \
  "$ACTIONS_ID_TOKEN_REQUEST_URL&audience=$audience" | jq -er .value)
body=$(jq -nc --arg role "$ROLE" --argjson number "$NUMBER" --arg kind "${KIND:-issue}" --arg title "${TITLE:-}" \
  '{role: $role, number: $number, kind: $kind, title: $title}')
curl -fsS --retry 3 --retry-all-errors --max-time 30 -X POST "${EVENTS_URL%/}/notify" \
  -H "Authorization: Bearer $token" -H 'Content-Type: application/json' --data "$body"
echo
