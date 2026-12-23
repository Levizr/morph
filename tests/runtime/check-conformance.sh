#!/usr/bin/env bash
# Conformance: `morph check` agrees with `morph build` on every fixture.
# PASS fixtures: check reports zero errors AND the build succeeds.
# FAIL fixtures: check reports the expected error code AND the build is
# blocked by the lint gate (not by some unrelated failure).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
CONF="$ROOT/tests/runtime/conformance"
MORPH="$ROOT/target/debug/morph"

checks=0
failures=0
check() {
    checks=$((checks + 1))
    if ! eval "$1"; then
        failures=$((failures + 1))
        printf 'FAIL %s\n' "$2"
    fi
}

cargo build -p morphc 2>/dev/null 1>&2 || {
    echo "[conformance] morphc BUILD FAILED"
    exit 1
}

run_pass() {
    local name="$1"
    local dir="$CONF/$name"
    rm -rf "$dir/.morph"
    local cout
    cout="$(cd "$dir" && "$MORPH" check 2>&1)"
    check "! grep -qE '^  error :' <<<\"\$cout\"" "$name check reports zero errors (got: $(grep -E '^  error :' <<<"$cout" | head -n 3))"
    if grep -qE '^  error :' <<<"$cout"; then
        return
    fi
    local bout rc=0
    bout="$(cd "$dir" && "$MORPH" build --no-upx 2>&1)" || rc=$?
    check "[ $rc -eq 0 ]" "$name build succeeds (rc=$rc)"
    check "! grep -rq '__MORPH_UNSUPPORTED:' \"\$dir/.morph/gen\"" "$name generated output has no unsupported markers"
    rm -rf "$dir/.morph"
}

run_fail() {
    local name="$1"
    local code="$2"
    local dir="$CONF/$name"
    rm -rf "$dir/.morph"
    local cout
    cout="$(cd "$dir" && "$MORPH" check 2>&1)" || true
    check "grep -q \"error : $code\" <<<\"\$cout\"" "$name check reports $code"
    local bout rc=0
    bout="$(cd "$dir" && "$MORPH" build --no-upx 2>&1)" || rc=$?
    check "[ $rc -ne 0 ]" "$name build fails (rc=$rc)"
    check "grep -q 'build blocked by' <<<\"\$bout\"" "$name build blocked by lint gate"
    rm -rf "$dir/.morph"
}

trap 'rm -rf "$CONF"/*/\.morph' EXIT

run_pass pass-full
run_pass pass-css
run_pass pass-js-types
run_pass pass-arrow-default
run_pass pass-export-spellings
run_pass pass-const-inits
run_pass pass-object-fn
run_pass pass-async
run_pass pass-obj-spread
run_pass pass-destructuring
run_pass pass-destructuring-assignments
run_pass pass-per-iteration-closures
run_pass pass-array-methods
run_pass pass-operators
run_pass pass-math
run_pass pass-date
run_pass pass-regexp
run_pass pass-collections
run_pass pass-object-array-statics
run_pass pass-string-number-url
run_pass pass-window
run_pass pass-late-values
run_pass pass-control-flow
run_pass pass-array-for-in
run_pass pass-new-target
run_pass pass-hoisting
run_pass pass-module-side-effects
run_pass pass-json-dot
run_pass pass-then-chain
run_pass pass-timer-args
run_pass pass-promise-statics
run_pass pass-fetch-request
run_pass pass-string-switch
run_pass pass-widening
run_pass pass-classes
run_pass pass-class-escape
run_pass pass-rule-warnings
run_pass pass-lint-config
run_pass pass-enums
run_pass pass-typeof-instanceof
run_pass pass-namespace-import
run_pass pass-tagged-template
run_pass pass-arguments
run_pass pass-js-5g
run_pass pass-js-6a
run_pass pass-js-6b
run_pass pass-js-6c
run_pass pass-js-6d
run_pass pass-js-6e
run_pass pass-jsx-spread
run_pass pass-component-children-empty
run_pass pass-component-children
run_pass pass-layout-groups
run_pass pass-js-globals-shadow
run_pass pass-chain-nonnull

run_fail fail-math-member mx-js-member
run_fail fail-window-member mx-window-member
run_fail fail-typeof-op mx-js-op
run_fail fail-instanceof-op mx-js-op
run_fail fail-js-delete-array mx-js-op
run_fail fail-js-delete-unknown mx-js-op
run_fail fail-js-delete-nested mx-js-op
run_fail fail-js-delete-reassigned mx-js-op
run_fail fail-generator mx-js-syntax
run_fail fail-with-stmt mx-js-syntax
run_fail fail-labeled-break mx-js-syntax
run_fail fail-import-meta mx-js-syntax
run_fail fail-dyn-import mx-js-syntax
run_fail fail-namespace mx-js-syntax
run_fail fail-call-spread mx-js-syntax
run_fail fail-str-method mx-js-method
run_fail fail-document-global mx-js-global
run_fail fail-state-scope mx-state-scope
run_fail fail-undefined-name mx-undefined
run_fail fail-missing-css mx-css-file-missing
run_fail fail-inline-style mx-style-prop
run_fail fail-state-init mx-state-init
run_fail fail-state-pattern mx-state-pattern
run_fail fail-class-expr-position mx-js-syntax
run_fail fail-class-component-body mx-js-syntax
run_fail fail-local-class-module-scope mx-js-syntax
run_fail fail-local-class-duplicate mx-js-syntax
run_fail fail-local-class-shadow mx-js-syntax
run_fail fail-effect-nested mx-effect-nested
run_fail fail-img-src mx-img-src
run_fail fail-event-value mx-event-value
run_fail fail-windowconfig-key mx-windowconfig-key
run_fail fail-windowconfig-type mx-windowconfig-type
run_fail fail-import-morph mx-import-morph
run_fail fail-morph-api-import mx-no-morph-import
run_fail fail-import-type mx-import-type
run_fail fail-effect-cb mx-effect-cb
run_fail fail-object-fn mx-js-syntax
run_fail fail-for-in-pattern mx-js-syntax
run_fail fail-then-chain mx-js-syntax
run_fail fail-then-chain-value mx-js-syntax
run_fail fail-tdz mx-js-syntax
run_fail fail-json-args mx-js-syntax
run_fail fail-date-call mx-js-syntax
run_fail fail-date-member mx-js-member
run_fail fail-date-spread mx-js-syntax
run_fail fail-date-arity mx-js-syntax
run_fail fail-date-method mx-js-method
run_fail fail-date-value mx-js-syntax
run_fail fail-date-op mx-js-op
run_fail fail-date-value-member mx-js-member
run_fail fail-date-boundary mx-js-syntax
run_fail fail-date-export mx-js-syntax
run_fail fail-date-return mx-js-syntax
run_fail fail-date-destructure mx-js-syntax
run_fail fail-date-assign mx-js-syntax
run_fail fail-date-field mx-js-syntax
run_fail fail-regexp-flags mx-js-syntax
run_fail fail-regexp-pattern mx-js-syntax
run_fail fail-regexp-new mx-js-member
run_fail fail-regexp-value mx-js-syntax
run_fail fail-regexp-member mx-js-member
run_fail fail-regexp-op mx-js-op
run_fail fail-regexp-condition mx-js-syntax
run_fail fail-regexp-export mx-js-syntax
run_fail fail-regexp-return mx-js-syntax
run_fail fail-regexp-destructure mx-js-syntax
run_fail fail-regexp-assign mx-js-syntax
run_fail fail-regexp-field mx-js-syntax
run_fail fail-regexp-annotation mx-js-syntax
run_fail fail-regexp-arity mx-js-syntax
run_fail fail-regexp-spread mx-js-syntax
run_fail fail-regexp-exec-sink mx-js-syntax
run_fail fail-regexp-call mx-js-syntax
run_fail fail-regexp-default mx-js-syntax
run_fail fail-regexp-template mx-js-syntax
run_fail fail-regexp-jsx mx-js-syntax
run_fail fail-collection-annotation mx-js-syntax
run_fail fail-collection-field mx-js-syntax
run_fail fail-collection-param mx-js-syntax
run_fail fail-collection-default mx-js-syntax
run_fail fail-collection-value mx-js-syntax
run_fail fail-collection-call mx-js-syntax
run_fail fail-collection-copy mx-js-syntax
run_fail fail-collection-ctor mx-js-syntax
run_fail fail-collection-method mx-js-syntax
run_fail fail-collection-mutate mx-js-syntax
run_fail fail-collection-op mx-js-op
run_fail fail-collection-condition mx-js-syntax
run_fail fail-collection-computed mx-js-syntax
run_fail fail-collection-destructure mx-js-syntax
run_fail fail-collection-jsx mx-js-syntax
run_fail fail-collection-template mx-js-syntax
run_fail fail-collection-spread mx-js-syntax
run_fail fail-collection-member mx-js-member
run_fail fail-collection-forin mx-js-syntax
run_fail fail-collection-foreach mx-js-syntax
run_fail fail-collection-assign mx-js-syntax
run_fail fail-statics-assign-target mx-js-syntax
run_fail fail-statics-assign-source mx-js-syntax
run_fail fail-statics-assign-spread mx-js-syntax
run_fail fail-statics-entries-arg mx-js-syntax
run_fail fail-statics-entries-arity mx-js-syntax
run_fail fail-statics-entries-spread mx-js-syntax
run_fail fail-statics-hasown-receiver mx-js-syntax
run_fail fail-statics-hasown-key mx-js-syntax
run_fail fail-statics-hasown-arity mx-js-syntax
run_fail fail-statics-from-callback mx-js-syntax
run_fail fail-statics-from-arg mx-js-syntax
run_fail fail-statics-from-spread mx-js-syntax
run_fail fail-statics-of-spread mx-js-syntax
run_fail fail-statics-value mx-js-syntax
run_fail fail-statics-computed mx-js-syntax
run_fail fail-url-no-args mx-js-syntax
run_fail fail-url-arity mx-js-syntax
run_fail fail-url-spread mx-js-syntax
run_fail fail-url-field mx-js-syntax
run_fail fail-url-member mx-js-member
run_fail fail-url-params-arity mx-js-syntax
run_fail fail-url-params-field mx-js-syntax
run_fail fail-url-params-member mx-js-member
run_fail fail-url-params-method-arity mx-js-syntax
run_fail fail-string-raw-call mx-js-syntax
run_fail fail-string-static-value mx-js-syntax
run_fail fail-number-static-value mx-js-syntax
run_fail fail-hasown-receiver mx-js-method
run_fail fail-array-extras-receiver mx-js-method
run_fail fail-array-extras-arity mx-js-syntax
run_fail fail-rest-arrow mx-js-syntax
run_fail fail-rest-method mx-js-syntax
run_fail fail-rest-nested mx-js-syntax
run_fail fail-rest-pattern mx-js-syntax
run_fail fail-rest-fixed-spread mx-js-syntax
run_fail fail-rest-missing-fixed mx-js-syntax
run_fail fail-rest-value mx-js-syntax
run_fail fail-rest-jsx mx-js-syntax
run_fail fail-rest-ctor-missing-fixed mx-js-syntax
run_fail fail-tag-member mx-js-syntax
run_fail fail-tag-computed mx-js-syntax
run_fail fail-tag-dynamic mx-js-syntax
run_fail fail-tag-async mx-js-syntax
run_fail fail-tag-generic mx-js-syntax
run_fail fail-tag-component mx-js-syntax
run_fail fail-tag-arity mx-js-syntax
run_fail fail-arguments-module mx-js-syntax
run_fail fail-arguments-no-rest mx-js-syntax
run_fail fail-arguments-nested mx-js-syntax
run_fail fail-arguments-param mx-js-syntax
run_fail fail-arguments-bind mx-js-syntax
run_fail fail-arguments-assign mx-js-syntax
run_fail fail-arguments-super mx-js-syntax
run_fail fail-arguments-unboxable mx-js-syntax
run_fail fail-enum-mixed mx-js-syntax
run_fail fail-enum-computed mx-js-syntax
run_fail fail-enum-member mx-js-syntax
run_fail fail-enum-reverse mx-js-syntax
run_fail fail-enum-value mx-js-syntax
run_fail fail-enum-assign mx-js-syntax
run_fail fail-enum-declare mx-js-syntax
run_fail fail-enum-nested mx-js-syntax
run_fail fail-enum-string-bare mx-js-syntax
run_fail fail-timer-args-short mx-js-syntax
run_fail fail-promise-race-fetch mx-js-syntax
run_fail fail-promise-position mx-js-syntax
run_fail fail-promise-resolve-fetch mx-js-syntax
run_fail fail-promise-non-array mx-js-syntax
run_fail fail-promise-arrow-return mx-js-syntax
run_fail fail-promise-return-empty mx-js-syntax
run_fail fail-lint-severity mx-key-misuse
run_fail fail-storage-member mx-js-member
run_fail fail-storage-property mx-js-member
run_fail fail-storage-bracket mx-js-member
run_fail fail-storage-arity mx-js-syntax
run_fail fail-storage-spread mx-js-syntax
run_fail fail-storage-value mx-js-member
run_fail fail-clipboard-member mx-js-member
run_fail fail-clipboard-property mx-js-member
run_fail fail-clipboard-bracket mx-js-member
run_fail fail-clipboard-arity mx-js-syntax
run_fail fail-clipboard-spread mx-js-syntax
run_fail fail-clipboard-html-arity mx-js-syntax
run_fail fail-clipboard-html-property mx-js-member
run_fail fail-clipboard-html-spread mx-js-syntax
run_fail fail-clipboard-value mx-js-member
run_fail fail-animation-frame-arity mx-js-syntax
run_fail fail-animation-frame-spread mx-js-syntax
run_fail fail-animation-frame-value mx-js-member
run_fail fail-animation-frame-callback mx-js-syntax
run_fail fail-animation-frame-params mx-js-syntax
run_fail fail-animation-frame-cancel-value mx-js-member
run_fail fail-animation-frame-cancel-arg mx-js-syntax
run_fail fail-animation-frame-noncallable mx-js-syntax
run_fail fail-animation-frame-named-params mx-js-syntax
run_fail fail-animation-frame-handle-write mx-js-syntax
run_fail fail-animation-frame-nested-named mx-js-syntax
run_fail fail-animation-frame-async mx-js-syntax
run_fail fail-animation-frame-cancel-fraction mx-js-syntax
run_fail fail-animation-frame-callable-write mx-js-syntax
run_fail fail-dialog-member mx-js-member
run_fail fail-dialog-property mx-js-member
run_fail fail-dialog-bracket mx-js-member
run_fail fail-dialog-arity mx-js-syntax
run_fail fail-dialog-spread mx-js-syntax
run_fail fail-dialog-value mx-js-member
run_fail fail-dialog-options mx-js-syntax
run_fail fail-dialog-option-key mx-js-member
run_fail fail-dialog-option-spread mx-js-syntax
run_fail fail-dialog-option-computed mx-js-member
run_fail fail-js-global-value mx-js-member
run_fail fail-js-global-spread mx-js-syntax
run_fail fail-js-global-arity mx-js-syntax
run_fail fail-js-clone-arity mx-js-syntax
run_fail fail-js-clone-native mx-js-syntax
run_fail fail-js-microtask-callback mx-js-syntax
run_fail fail-js-microtask-async mx-js-syntax
run_fail fail-js-microtask-local mx-js-syntax
run_fail fail-js-crypto-member mx-js-member
run_fail fail-js-console-method mx-js-member
run_fail fail-jsx-spread-native mx-js-syntax
run_fail fail-jsx-spread-opaque mx-js-syntax
run_fail fail-jsx-spread-shadow mx-js-syntax
run_fail fail-jsx-spread-shape mx-js-syntax
run_fail fail-jsx-spread-unknown mx-component-prop
run_fail fail-jsx-spread-missing mx-component-required
run_fail fail-component-children mx-component-children
run_fail fail-component-children-value mx-component-children
run_fail fail-static-block mx-js-syntax
run_fail fail-private-in mx-js-syntax
run_fail fail-auto-accessor mx-js-syntax
run_fail fail-string-destructure mx-js-syntax
run_fail fail-class-object-rest mx-js-syntax
run_fail fail-computed-class-write mx-js-syntax
run_fail fail-computed-class-read mx-js-syntax
run_fail fail-object-super mx-js-syntax
run_fail fail-for-init-destructure mx-js-syntax

echo "[conformance] $checks checks, $failures failures"
[ "$failures" -eq 0 ]
