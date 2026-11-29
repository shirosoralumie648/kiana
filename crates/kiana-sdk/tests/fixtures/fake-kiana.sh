#!/bin/sh
set -eu

fail() {
    printf '%s\n' "$*" >&2
    exit 91
}

read_line() {
    IFS= read -r line || fail 'Unexpected stdin EOF'
}

expect_line() {
    read_line
    [ "$line" = "$1" ] || fail "Unexpected input: $line"
}

expect_user() {
    expect_line '{"type":"user","message":{"role":"user","content":[{"type":"text","text":'"$1"'}]}}'
}

control() {
    read_line
    request_id=${line#*'"request_id":"'}
    request_id=${request_id%%\"*}
    [ -n "$request_id" ] || fail 'Missing control request ID'
    [ "$line" = '{"type":"control_request","request_id":"'"$request_id"'","request":{"subtype":"'"$1"'"}}' ] ||
        fail "Unexpected control request: $line"
}

acknowledge() {
    printf '{"type":"control_response","response":{"subtype":"success","requestId":"%s"}}\n' "$request_id"
}

permission() {
    printf '{"type":"control_request","requestId":"%s","request":{"subtype":"can_use_tool","tool_name":"Write","input":{"requestId":"preserve me"},"tool_use_id":"%s"}}\n' "$1" "$1"
}

result() {
    printf '{"type":"result","subtype":"success","is_error":false,"result":"%s","session_id":"fixture","num_turns":1,"total_cost_usd":0,"usage":{"input":1,"output":2,"cacheRead":0,"cacheWrite":0,"totalTokens":3,"cost":0},"stop_reason":"stop","permission_denials":[],"structured_output":%s}\n' "$1" "${2:-null}"
}

[ "$#" -ge 6 ] || fail 'Missing fixed arguments'
[ "$1 $2 $3 $4 $5" = '--print --input-format stream-json --output-format stream-json' ] ||
    fail "Unexpected fixed arguments: $*"
shift 5

model=''
schema=''
permission_tool=''
if [ "$1" = '--model' ]; then
    model=$2
    shift 2
fi
if [ "$1" = '--json-schema' ]; then
    schema=$2
    shift 2
fi
if [ "$1" = '--permission-prompt-tool' ]; then
    permission_tool=$2
    shift 2
fi

[ "$#" -eq 1 ] || fail "Unexpected extra arguments: $*"
printf '{"type":"session","id":"fixture","pid":%s}\n' "$$"
case "$1" in
    basic)
        [ "$model" = 'fixture model' ] || fail "Unexpected model: $model"
        [ "$schema$permission_tool" = '' ] || fail 'Unexpected optional arguments'
        [ -f cwd-marker ] || fail "Unexpected cwd: $PWD"
        [ "$KIANA_SDK_TEST_VALUE" = 'fixture env' ] || fail 'Unexpected environment'
        expect_user '"hi\n\"世界\""'
        printf '%s\r\n' '{"type":"assistant","message":"你好"}'
        result 'hello'
        ;;
    error)
        expect_user '"fail"'
        printf 'child failed\nsecond line\n' >&2
        exit 23
        ;;
    structured)
        [ "$schema" = '{"type":"object","properties":{"turn":{"type":"number","minimum":1}}}' ] ||
            fail "Unexpected schema: $schema"
        expect_user '"first"'
        result 'first result' '{"turn":1}'
        expect_user '"second"'
        result 'second result' '{"turn":2}'
        ;;
    permission)
        [ "$permission_tool" = 'stdio' ] || fail "Unexpected permission tool: $permission_tool"
        expect_user '"permission"'
        permission 'allow-id'
        expect_line '{"type":"control_response","response":{"subtype":"success","request_id":"allow-id","response":{"behavior":"allow","updatedInput":{"path":"/sample","size":2},"updatedPermissions":[],"toolUseID":"allow-id"}}}'
        permission 'deny-id'
        expect_line '{"type":"control_response","response":{"subtype":"success","request_id":"deny-id","response":{"behavior":"deny","message":"denied","interrupt":true,"toolUseID":"deny-id"}}}'
        permission 'error-id'
        expect_line '{"type":"control_response","response":{"subtype":"error","request_id":"error-id","error":"decision failed"}}'
        result 'permission responses received'
        ;;
    cancel)
        expect_user '"cancel"'
        permission 'cancel-id'
        control 'interrupt'
        printf '%s\n' '{"type":"control_cancel_request","requestId":"cancel-id"}'
        acknowledge
        control 'interrupt'
        acknowledge
        result 'no late permission response'
        ;;
    interrupt)
        expect_user '"interrupt me"'
        printf '%s\n' '{"type":"assistant","message":"waiting"}'
        control 'interrupt'
        acknowledge
        printf '%s\n' '{"type":"control_response","response":{"subtype":"success","request_id":"unmatched"}}'
        result 'interrupt acknowledged'
        ;;
    ignore-close)
        trap 'printf "received SIGTERM\n" >&2' TERM
        expect_user '"capture pid"'
        control 'end_session'
        printf 'received end_session\n' >&2
        while :; do
            IFS= read -r line || :
        done
        ;;
    hold|partial)
        mode=$1
        expect_user '"hold"'
        if [ "$mode" = 'partial' ]; then
            printf 'stopped mid-result\n' >&2
            printf '%s\n%s' '{"type":"assistant","message":"waiting"}' '{"type":"result"'
        else
            printf '%s\n' '{"type":"assistant","message":"waiting"}'
        fi
        read_line
        fail "Unexpected input while holding: $line"
        ;;
    *) fail "Unknown fixture mode: $1" ;;
esac

control 'end_session'
acknowledge
