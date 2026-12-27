#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
source /etc/os-release
[[ $ID == ubuntu && $VERSION_ID == 24.04 && $(uname -m) == x86_64 ]]
npm ci --prefix web --ignore-scripts --no-audit --no-fund
npm run build --prefix web
cargo build --release --locked --bin sharilla
name=SHARillA-LAN-Ubuntu-24.04-x64
mkdir -p dist
mkdir "dist/$name"
dest="dist/$name"
install -m 755 target/release/sharilla deploy/ubuntu/install.sh "$dest/"
install -m 644 LICENSE deploy/sharilla.service deploy/ubuntu/README.md "$dest/"
mkdir "$dest/docs"
cp -r docs/licenses docs/{ACCESS,API,FILES,STORAGE,SERVER,PSINA}.md "$dest/docs/"
git rev-parse HEAD > "$dest/REVISION"
(
  cd "$dest"
  ./sharilla --version
  ldd ./sharilla
  find . -type f ! -name SHA256SUMS -print0 | LC_ALL=C sort -z | xargs -0 sha256sum > SHA256SUMS
)
cd dist
tar --owner=0 --group=0 --numeric-owner -czf "$name.tar.gz" "$name"
sha256sum "$name.tar.gz" > "$name.tar.gz.sha256"
