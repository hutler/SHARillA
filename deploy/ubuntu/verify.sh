#!/usr/bin/env bash
# Only on an empty, disposable GitHub runner.
set -euo pipefail
[[ ${GITHUB_ACTIONS:-} == true && ${RUNNER_OS:-} == Linux ]]
umask 077
here=$(pwd)
cd "$RUNNER_TEMP"
name=SHARillA-LAN-Ubuntu-24.04-x64
sha256sum -c "$name.tar.gz.sha256"
tar -xzf "$name.tar.gz"
cd "$name"
test "$(cat REVISION)" = "$GITHUB_SHA"
sha256sum -c SHA256SUMS
ip=192.168.58.23
dns=kb.studio.test
sudo ip netns add kbclient
sudo ip link add kbhost type veth peer name kbpeer
sudo ip link set kbpeer netns kbclient
sudo ip address add "$ip/24" dev kbhost
sudo ip link set kbhost up
sudo ip -n kbclient addr add 192.168.58.24/24 dev kbpeer
sudo ip -n kbclient link set kbpeer up
sudo ip -n kbclient link set lo up
openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj /CN=Disposable -keyout ca.key -out ca.pem 2>/dev/null
openssl req -new -newkey rsa:2048 -nodes -subj "/CN=$dns" -keyout key.pem -out server.csr 2>/dev/null
printf 'subjectAltName=DNS:%s\nextendedKeyUsage=serverAuth\n' "$dns" > san.ext
openssl x509 -req -in server.csr -CA ca.pem -CAkey ca.key -CAcreateserial -days 1 -extfile san.ext -out chain.pem
if sudo bash install.sh "$ip" 8451 wrong.studio.test chain.pem key.pem; then exit 1; fi
sudo bash install.sh "$ip" 8451 "$dns" chain.pem key.pem
if sudo bash install.sh "$ip" 8452 "$dns" chain.pem key.pem; then exit 1; fi
test "$(systemctl show sharilla -p User --value)" = sharilla
test "$(sudo stat -c '%U:%G:%a' /etc/sharilla/owner.key)" = root:sharilla:640
test "$(sudo stat -c '%U:%G:%a' /var/lib/sharilla)" = sharilla:sharilla:700
sudo ip netns exec kbclient curl --noproxy '*' --resolve "$dns:8451:$ip" --cacert ca.pem --fail --silent --show-error "https://$dns:8451/healthz"
sudo ip netns exec kbclient python3 "$here/deploy/ubuntu/check-client.py"
sudo systemctl stop sharilla
sudo cp -a /var/lib/sharilla /var/lib/sharilla-copy
sudo -u sharilla /usr/local/bin/sharilla --db /var/lib/sharilla-copy/sharilla.db --files /var/lib/sharilla-copy/files --verify-files
sudo ip netns delete kbclient
