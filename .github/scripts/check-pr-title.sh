#!/usr/bin/env bash
# Fails unless <title> is a Conventional Commits title, since the squash makes it the commit message.
set -euo pipefail

TYPES='feat|fix|docs|chore|refactor|test|ci|build|perf|style|revert|release'

main() {
    local title=${1-}
    if ! [[ $title =~ ^($TYPES)(\([a-z0-9-]+\))?!?:\ [^\ ] ]]; then
        echo "error: the title \`$title\` is not \`<type>: <summary>\`, with a type among ${TYPES//|/, }" >&2
        exit 1
    fi
}

main "$@"
