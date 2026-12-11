#!/usr/bin/env bash
# Prints the Homebrew formula of release <version>, with the checksums of its archives from <SHA256SUMS>.
set -euo pipefail

REPO=https://github.com/whiitex/octotask

main() {
    local version=${1:?usage: homebrew-formula.sh <version> <SHA256SUMS>}
    local sums=${2:?usage: homebrew-formula.sh <version> <SHA256SUMS>}
    local base="$REPO/releases/download/v$version"
    local mac_arm mac_intel linux_arm linux_intel
    mac_arm=$(archive "$base" "$sums" aarch64-apple-darwin)
    mac_intel=$(archive "$base" "$sums" x86_64-apple-darwin)
    linux_arm=$(archive "$base" "$sums" aarch64-unknown-linux-musl)
    linux_intel=$(archive "$base" "$sums" x86_64-unknown-linux-musl)

    cat <<EOF
# Written by the release workflow of $REPO: do not edit by hand.
class Octok < Formula
  desc "Run the same git operation on every repository of a project"
  homepage "$REPO"
  version "$version"
  license "MIT"

  on_macos do
    on_arm do
$mac_arm
    end
    on_intel do
$mac_intel
    end
  end

  on_linux do
    on_arm do
$linux_arm
    end
    on_intel do
$linux_intel
    end
  end

  def install
    bin.install "octok"
  end

  test do
    assert_equal "octok #{version}", shell_output("#{bin}/octok --version").strip
  end
end
EOF
}

# The url and sha256 lines of the archive of <target>.
archive() {
    local base=$1 sums=$2 target=$3
    local file="octok-$target.tar.gz" sum
    sum=$(awk -v file="$file" '$2 == file { print $1 }' "$sums")
    if [ -z "$sum" ]; then
        echo "error: $sums has no checksum for $file" >&2
        exit 1
    fi
    echo "      url \"$base/$file\""
    echo "      sha256 \"$sum\""
}

main "$@"
