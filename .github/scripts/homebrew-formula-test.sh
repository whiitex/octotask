#!/usr/bin/env bash
# Tests of homebrew-formula.sh.
set -uo pipefail

script="$(cd "$(dirname "$0")" && pwd)/homebrew-formula.sh"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
failures=0

TARGETS=(aarch64-apple-darwin x86_64-apple-darwin aarch64-unknown-linux-musl x86_64-unknown-linux-musl)

main() {
    write_sums "$work/SHA256SUMS" "${TARGETS[@]}"
    local formula
    formula=$("$script" 1.2.3 "$work/SHA256SUMS")

    check "it names the version" grep -q '^  version "1.2.3"$' <<<"$formula"
    local target
    for target in "${TARGETS[@]}"; do
        check "it downloads $target from the release" \
            grep -q "url \"https://github.com/whiitex/octotask/releases/download/v1.2.3/octok-$target.tar.gz\"" <<<"$formula"
        check "it checks the archive of $target" grep -q "sha256 \"$(sum_of "$target")\"" <<<"$formula"
    done
    if command -v ruby >/dev/null; then
        check "it is valid Ruby" ruby -c <<<"$formula"
    fi

    write_sums "$work/partial" aarch64-apple-darwin x86_64-apple-darwin aarch64-unknown-linux-musl
    check "it fails when an archive is missing" not "$script" 1.2.3 "$work/partial"
    check "it fails without a checksums file" not "$script" 1.2.3 "$work/none"

    if [ "$failures" -gt 0 ]; then
        echo "$failures failed"
        exit 1
    fi
    echo "all passed"
}

write_sums() {
    local file=$1 target
    shift
    for target in "$@"; do
        echo "$(sum_of "$target")  octok-$target.tar.gz"
    done >"$file"
}

# A fake checksum, different for every target.
sum_of() {
    printf '%s' "$1" | shasum -a 256 | cut -d' ' -f1
}

not() {
    ! "$@"
}

check() {
    local name=$1
    shift
    if "$@" >/dev/null 2>&1; then
        echo "ok: $name"
    else
        echo "FAIL: $name"
        failures=$((failures + 1))
    fi
}

main "$@"
