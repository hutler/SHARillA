#!/usr/bin/env bash
# Dedicated, disposable GitHub-hosted Ubuntu runner only.
set -euo pipefail
[[ ${GITHUB_ACTIONS:-} == true && ${RUNNER_ENVIRONMENT:-} == github-hosted && $RUNNER_OS == Linux ]]
umask 077
export KB_PILOT="$PWD/deploy/ubuntu/six/pilot.py"
cd "$RUNNER_TEMP/SHARillA-LAN-Ubuntu-24.04-x64"
sha256sum -c SHA256SUMS
test "$(cat REVISION)" = f5f60fb85ffadc71f1c8005f95ac02e3625742d1
ip=192.168.56.10
sudo ip netns add kbclient
trap 'sudo systemctl stop sharilla.service 2>/dev/null || true; sudo ip netns delete kbclient' EXIT
sudo ip link add kbhost type veth peer name kbpeer
sudo ip link set kbpeer netns kbclient
sudo ip addr add "$ip/24" dev kbhost
sudo ip link set kbhost up
sudo ip -n kbclient addr add 192.168.56.11/24 dev kbpeer
sudo ip -n kbclient link set kbpeer up
sudo ip -n kbclient link set lo up
printf '%s kb.studio.test psina.studio.test\n' "$ip" | sudo tee -a /etc/hosts >/dev/null
openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj /CN=Transient -keyout ca.key -out ca.pem 2>/dev/null
for name in kb psina; do
  openssl req -new -newkey rsa:2048 -nodes -subj "/CN=$name.studio.test" -keyout "$name.key" -out "$name.csr" 2>/dev/null
  printf 'subjectAltName=DNS:%s.studio.test\nextendedKeyUsage=serverAuth\n' "$name" > san.ext
  openssl x509 -req -in "$name.csr" -CA ca.pem -CAkey ca.key -CAcreateserial -days 1 -extfile san.ext -out "$name.pem"
done
sudo bash install.sh "$ip" 8449 kb.studio.test kb.pem kb.key
sudo ip netns exec kbclient python3 -I -B "$KB_PILOT" local --ip "$ip" --direct-ip --ca ca.pem
export KB_CERT_DIR="$PWD"
cd "$GITHUB_WORKSPACE/psina-lab"
node ../deploy/ubuntu/six/verify.mjs
