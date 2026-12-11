#!/usr/bin/env bash
# Tests of check-pr-title.sh.
set -uo pipefail

script="$(cd "$(dirname "$0")" && pwd)/check-pr-title.sh"
failures=0

main() {
    accepts "a feature" "feat: add project and repo registry"
    accepts "a fix" "fix: keep the colors of octok up"
    accepts "a scope" "chore(deps): bump the cargo group with 5 updates"
    accepts "a breaking change" "feat!: rename octok up"
    accepts "a release to main" "release: repo cache and octok new"
    accepts "a release on staging" "chore: release 0.2.0"
    accepts "every other type" "docs: x" "refactor: x" "test: x" "ci: x" "build: x" "perf: x" "style: x" "revert: x"

    rejects "no type" "add project registry"
    rejects "an unknown type" "feature: add project registry"
    rejects "an upper-case type" "Feat: add project registry"
    rejects "no space after the colon" "feat:add project registry"
    rejects "an empty summary" "feat: "
    rejects "an empty scope" "feat(): add project registry"
    rejects "an empty title" ""

    if [ "$failures" -gt 0 ]; then
        echo "$failures failed"
        exit 1
    fi
    echo "all passed"
}

accepts() {
    local name=$1 title
    shift
    for title in "$@"; do
        if "$script" "$title" >/dev/null 2>&1; then
            echo "ok: accepts $name ($title)"
        else
            fail "accepts $name ($title)"
        fi
    done
}

rejects() {
    local name=$1 title=$2
    if "$script" "$title" >/dev/null 2>&1; then
        fail "rejects $name ($title)"
    else
        echo "ok: rejects $name"
    fi
}

fail() {
    echo "FAIL: $1"
    failures=$((failures + 1))
}

main "$@"
