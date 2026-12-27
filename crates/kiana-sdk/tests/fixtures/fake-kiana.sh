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

failed_result() {
    printf '%s\n' '{"type":"result","subtype":"error_during_execution","is_error":true,"result":"failed", "session_id":"fixture","num_turns":1,"total_cost_usd":0,"usage":{"input":1,"output":2,"cacheRead":0,"cacheWrite":0,"totalTokens":3,"cost":0},"stop_reason":"aborted","permission_denials":[],"structured_output":null}'
}

[ "$#" -ge 6 ] || fail 'Missing fixed arguments'
[ "$1 $2 $3 $4 $5" = '--print --input-format stream-json --output-format stream-json' ] ||
    fail "Unexpected fixed arguments: $*"
shift 5

model=''
schema=''
permission_tool=''
permission_mode=''
while [ "$#" -gt 1 ]; do
    case "$1" in
        --model)
            model=$2
            shift 2
            ;;
        --json-schema)
            schema=$2
            shift 2
            ;;
        --permission-prompt-tool)
            permission_tool=$2
            shift 2
            ;;
        --permission-mode)
            permission_mode=$2
            shift 2
            ;;
        *)
            fail "Unexpected extra arguments: $*"
            ;;
    esac
done

[ "$#" -eq 1 ] || fail "Unexpected extra arguments: $*"
case "$1" in
    startup_auth_crash)
        printf 'Error: No models available. Use /login to log into a provider.\n' >&2
        exit 3
        ;;
    startup_exit_crash)
        printf 'fatal boot error on stderr\n' >&2
        exit 42
        ;;
esac
printf '{"type":"session","id":"fixture","pid":%s}\n' "$$"
case "$1" in
    basic)
        [ "$model" = 'fixture model' ] || fail "Unexpected model: $model"
        [ "$permission_mode" = 'read-only' ] || fail "Expected default read-only permission mode, got: $permission_mode"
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
    stderr_tail)
        expect_user '"fail"'
        head -c 100000 /dev/zero | tr '\000' x >&2
        printf 'tail marker\n' >&2
        exit 23
        ;;
    dropped_query)
        expect_user '"first"'
        control 'interrupt'
        acknowledge
        printf '%s\n' '{"type":"text_delta","delta":"stale first turn"}'
        failed_result
        expect_user '"second"'
        result 'second result'
        ;;
    timed_out_query)
        expect_user '"first"'
        control 'interrupt'
        failed_result
        expect_user '"second"'
        acknowledge
        result 'second result'
        ;;
    ignored_interrupt)
        trap 'printf "received SIGTERM after interrupt\n" >&2' TERM
        expect_user '"never finishes"'
        control 'interrupt'
        printf 'interrupt received without turn completion\n' >&2
        acknowledge
        while :; do
            IFS= read -r line || :
        done
        ;;
    dropped_session)
        expect_user '"in flight"'
        control 'interrupt'
        acknowledge
        failed_result
        ;;
    flood)
        expect_user '"flood"'
        flood_line='{"type":"text_delta","delta":"xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx"}'
        i=0
        while [ "$i" -lt 4000 ]; do
            printf '%s\n' "$flood_line"
            i=$((i + 1))
        done
        : >"${KIANA_SDK_FLOOD_MARKER:?}"
        result 'flooded'
        ;;
    delta_stream|prompt_stderr)
        expect_user '"stream text"'
        printf '%s\n' \
            '{"type":"text_delta","delta":"Hello, "}' \
            '{"type":"message_update","assistantMessageEvent":{"type":"thinking_delta","contentIndex":0,"delta":"hidden"}}' \
            '{"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":1,"delta":"世界!"}}'
        if [ "$1" = 'delta_stream' ]; then
            result '' '{"ok":true}'
        else
            head -c 100000 /dev/zero | tr '\000' x >&2
            printf 'warning before result\n' >&2
            result 'Final answer.' '{"ok":true}'
        fi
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
    permission_closure)
        [ "$permission_tool" = 'stdio' ] || fail "Unexpected permission tool: $permission_tool"
        expect_user '"permission"'
        permission 'closure-id'
        expect_line '{"type":"control_response","response":{"subtype":"success","request_id":"closure-id","response":{"behavior":"deny","message":"writes disabled","interrupt":false,"toolUseID":"closure-id"}}}'
        result 'closure response received'
        ;;
    permission_panic)
        [ "$permission_tool" = 'stdio' ] || fail "Unexpected permission tool: $permission_tool"
        expect_user '"panic test"'
        for id in sync-panic async-panic; do
            permission "$id"
            expect_line '{"type":"control_response","response":{"subtype":"error","request_id":"'"$id"'","error":"permission handler panicked"}}'
        done
        permission 'after-panic'
        expect_line '{"type":"control_response","response":{"subtype":"error","request_id":"after-panic","error":"handler still available"}}'
        result 'query completed after callback panics'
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
    failed_interrupt)
        expect_user '"interrupt me"'
        control 'interrupt'
        failed_result
        acknowledge
        ;;
    failed_turn|failed_without_ack|failed_wrong_ack|failed_bad_stdout|failed_with_signal)
        expect_user '"fail"'
        failed_result
        ;;
    close_inflight)
        expect_user '"fail"'
        control 'end_session'
        failed_result
        acknowledge
        exit 1
        ;;
    failed_traps_term)
        trap 'exit 1' TERM
        expect_user '"fail"'
        failed_result
        ;;
    failed_then_success)
        expect_user '"fail"'
        failed_result
        expect_user '"recover"'
        result 'recovered'
        ;;
    clean_without_ack|clean_without_ack_warning|clean_reject_end)
        expect_user '"finish"'
        result 'finished'
        ;;
    stdout_eof)
        expect_user '"read failure"'
        exec 1>&-
        read_line
        fail "Unexpected input with stdout closed: $line"
        ;;
    stdout_bad_line)
        expect_user '"read failure"'
        control 'interrupt'
        printf '%s\n' '{"type":"result"'
        read_line
        fail "Unexpected input after invalid frame: $line"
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
case "$1" in
    failed_without_ack)
        printf 'no end acknowledgement\n' >&2
        exit 1
        ;;
    failed_wrong_ack)
        printf '%s\n' '{"type":"control_response","response":{"subtype":"success","request_id":"unmatched"}}'
        exit 1
        ;;
    clean_without_ack) exit 0 ;;
    clean_without_ack_warning)
        printf 'warning while closing without acknowledgement\n' >&2
        exit 0
        ;;
    clean_reject_end)
        printf '{"type":"control_response","response":{"subtype":"error","requestId":"%s","error":"end rejected"}}\n' "$request_id"
        exit 0
        ;;
    dropped_session)
        printf 'end_session acknowledged\n' >"$KIANA_SDK_DROP_MARKER"
        ;;
esac
acknowledge
case "$1" in
    prompt_stderr) printf 'warning after end_session\n' >&2 ;;
    failed_bad_stdout)
        printf '%s' '{"type":"result"'
        exit 1
        ;;
    failed_traps_term)
        read_line
        fail "Unexpected input after close acknowledgement: $line"
        ;;
    failed_with_signal) kill -TERM "$$" ;;
    failed_turn|failed_interrupt|failed_then_success) exit 1 ;;
esac
