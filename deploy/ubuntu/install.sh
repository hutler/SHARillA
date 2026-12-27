#!/usr/bin/env bash
# First install only. Never replace an existing database or owner key.
set -euo pipefail
umask 077
die() { echo "$*" >&2; exit 1; }
[[ $EUID == 0 && $# == 5 ]] || die 'Usage: sudo bash install.sh LAN_IPV4 PORT HOST CHAIN_PEM KEY_PEM'
source /etc/os-release
[[ $ID == ubuntu && $VERSION_ID == 24.04 && $(uname -m) == x86_64 ]] || die 'Requires Ubuntu 24.04 x86_64'
[[ -d /run/systemd/system ]] || die 'Requires systemd'
ip=$1 port=$2 host=$3 cert=$4 key=$5
[[ $port =~ ^[1-9][0-9]{3,4}$ ]] && ((port >= 1024 && port <= 65535)) || die 'Expected port 1024..65535'
[[ $ip =~ ^(10\.|192\.168\.|172\.(1[6-9]|2[0-9]|3[01])\.)[0-9.]+$ ]] || die 'Expected a private IPv4 address'
ip -o -4 addr show | awk '{split($4,a,"/");print a[1]}' | grep -Fx "$ip" >/dev/null || die 'IP is not assigned here'
[[ -z $(ss -H -ltn "sport = :$port") ]] || die 'TCP port in use'
[[ $host =~ ^[a-z0-9]([a-z0-9-]*[a-z0-9])?(\.[a-z0-9]([a-z0-9-]*[a-z0-9])?)+$ ]] || die 'Expected lower-case DNS name or LAN IP'
[[ -f $cert && -f $key ]] || die 'Missing certificate or key'
if [[ $host =~ ^[0-9.]+$ ]]; then
  [[ $host == "$ip" ]] || die 'IP mismatch'
  check=(-checkip "$ip")
else
  check=(-checkhost "$host")
fi
openssl x509 -in "$cert" -noout -checkend 0 >/dev/null || die 'Expired certificate'
openssl x509 -in "$cert" -noout -ext subjectAltName | grep -qE 'DNS:|IP Address:' || die 'Missing SAN'
openssl x509 -in "$cert" -noout "${check[@]}" | grep -q 'does match certificate' || die 'Certificate name mismatch'
pub=$(openssl x509 -in "$cert" -pubkey -noout)
keypub=$(openssl pkey -in "$key" -passin pass: -pubout)
[[ $pub == "$keypub" ]] || die 'Certificate/key mismatch'
for path in /usr/local/bin/sharilla /etc/sharilla /var/lib/sharilla /etc/systemd/system/sharilla.service; do
  [[ ! -e $path && ! -L $path ]] || die "Already exists: $path"
done
if getent passwd sharilla >/dev/null || getent group sharilla >/dev/null || systemctl cat sharilla.service >/dev/null 2>&1; then
  die 'An existing installation or account was found'
fi
base=$(cd "$(dirname "$0")" && pwd)
(cd "$base" && sha256sum --check SHA256SUMS)
useradd --system --user-group --home-dir /var/lib/sharilla --shell /usr/sbin/nologin sharilla
install -m 0755 "$base/sharilla" /usr/local/bin/sharilla
install -d -o root -g sharilla -m 0750 /etc/sharilla
install -o root -g sharilla -m 0640 "$cert" /etc/sharilla/chain.pem
install -o root -g sharilla -m 0640 "$key" /etc/sharilla/key.pem
(set -C; /usr/local/bin/sharilla --generate-key > /etc/sharilla/owner.key)
chown root:sharilla /etc/sharilla/owner.key
chmod 0640 /etc/sharilla/owner.key
unit=/etc/systemd/system/sharilla.service
sed -e "s|192\.168\.10\.23:8443|$ip:$port|" -e "s|kb\.studio\.test:8443|$host:$port|" "$base/sharilla.service" > "$unit"
chmod 0644 "$unit"
systemd-analyze verify "$unit"
systemctl daemon-reload
systemctl start sharilla.service
for i in {1..50}; do
  if ss -H -ltn "sport = :$port" | grep -F "$ip:$port " >/dev/null && systemctl is-active --quiet sharilla; then
    echo "Ready for client TLS check: https://$host:$port/healthz"
    exit 0
  fi
  sleep .2
done
die 'Startup failed. Inspect journalctl -u sharilla. Files retained for diagnosis.'
