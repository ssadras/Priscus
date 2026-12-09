#!/bin/sh
# Builds static musl binaries for both architectures and packs one server tarball
# per architecture into dist/. Needs cargo-zigbuild and zig.
set -eu

cd "$(dirname "$0")/.."

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
archs="x86_64 aarch64"

rm -rf dist
mkdir -p dist/agents

for arch in $archs; do
    target=$arch-unknown-linux-musl
    cargo zigbuild --release --target "$target" -p priscus-agent -p priscus-server
    cp "target/$target/release/priscus-agent" "dist/agents/priscus-agent-$arch"
done
(cd dist/agents && sha256sum priscus-agent-* >SHA256SUMS)

for arch in $archs; do
    name=priscus-server-$version-$arch
    stage=dist/$name
    mkdir -p "$stage/bin" "$stage/share" "$stage/deploy"
    cp "target/$arch-unknown-linux-musl/release/priscus-server" "$stage/bin/"
    cp -r dist/agents "$stage/share/agents"
    cp -r deploy/systemd deploy/install-server.sh deploy/server.example.toml "$stage/deploy/"
    cp scripts/acceptance/restore-check.sh "$stage/deploy/"
    cp LICENSE README.md "$stage/"
    tar -czf "dist/$name.tar.gz" -C dist "$name"
    rm -rf "$stage"
done

ls -l dist/agents dist/*.tar.gz
