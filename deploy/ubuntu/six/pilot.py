#!/usr/bin/env python3
"""SHARillA v0.8.0, single-host LAN pilot. Python stdlib only."""
import argparse
import base64
import hashlib
import http.client
import ipaddress
import json
import os
from pathlib import Path
import re
import socket
import ssl
import stat
import subprocess
import sys
import time
from urllib.parse import urlsplit, parse_qs

BINARY = "bb3dab1ba2c1d85d906680bab8ea53c1f757566d5e84dc0b150f8b0b451091ac"
UNIT_HASH = "3212c41b65305fdaad11c947d7fbc20fa8904f49a4a438e97bd050aca0a0d21d"
UNIT = Path("/etc/systemd/system/sharilla.service")
DROP = UNIT.with_name("sharilla.service.d") / "80-lan-psina.conf"
CFG = Path("/etc/sharilla/lan-psina")
ENDPOINTS = {"authorization_endpoint": "authorize", "token_endpoint": "token",
             "jwks_uri": "jwks", "userinfo_endpoint": "userinfo", "revocation_endpoint": "revoke"}


class Refused(Exception):
    pass


def require(ok, message):
    if not ok:
        raise Refused(message)


def profile(ip, zone):
    addr = ipaddress.IPv4Address(ip)
    require(any(addr in ipaddress.ip_network(n) for n in
                ("10.0.0.0/8", "192.168.0.0/16", "172.16.0.0/12")), "Expected private IPv4")
    require(len(zone) <= 245 and all(re.fullmatch(r"[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?", s)
                                    for s in zone.split(".")), "Invalid DNS zone")
    return {"ip": str(addr), "issuer": f"https://psina.{zone}:8443",
            "kb": f"https://kb.{zone}:8449"}


def call(p, tls, service, path, status=200, method="GET", headers=None, body=None):
    url = urlsplit(p[service])
    if not p.get("direct_ip"):
        answers = socket.getaddrinfo(url.hostname, url.port, type=socket.SOCK_STREAM)
        require({row[4][0] for row in answers} == {p["ip"]}, service + " DNS mismatch")
    conn = http.client.HTTPSConnection(url.hostname, url.port, timeout=8, context=tls)
    try:
        # Keep hostname verification, SNI and Host. Connect only to the checked IPv4.
        with socket.create_connection((p["ip"], url.port), timeout=8) as sock:
            conn.sock = tls.wrap_socket(sock, server_hostname=url.hostname)
            conn.request(method, path, body=body, headers=headers or {})
            response = conn.getresponse()
            require(response.status == status, f"{service} {path} HTTP {response.status}")
            data = response.read(65537)
            require(len(data) <= 65536, "Large response")
            if service == "kb":
                require(response.getheader("Cache-Control") == "no-store", "Unexpected cache policy")
            if status >= 400:
                require(not data, "Unexpected error body")
                return None
            if path == "/readyz":
                return None
            value = json.loads(data)
            require(isinstance(value, dict), "Expected JSON object")
            return value
    finally:
        conn.close()


def issuer_check(p, tls):
    call(p, tls, "issuer", "/readyz")
    m = call(p, tls, "issuer", "/.well-known/openid-configuration")
    require(m.get("issuer") == p["issuer"] and all(
        m.get(k) == p["issuer"] + "/oidc/" + v for k, v in ENDPOINTS.items()), "OIDC origin mismatch")
    for field, value in [("token_endpoint_auth_methods_supported", "client_secret_basic"),
                         ("code_challenge_methods_supported", "S256"),
                         ("id_token_signing_alg_values_supported", "EdDSA")]:
        require(isinstance(m.get(field), list) and value in m[field], "Unsupported " + field)
    require(m.get("backchannel_logout_supported") is True and
            m.get("backchannel_logout_session_supported") is True, "Missing logout support")
    keys = call(p, tls, "issuer", "/oidc/jwks").get("keys")
    require(isinstance(keys, list) and any(isinstance(k, dict) and k.get("kid") and
            k.get("kty") == "OKP" and k.get("crv") == "Ed25519" and k.get("x")
            for k in keys), "No public signing key")
    print("PSina", "IPv4" if p.get("direct_ip") else "DNS", "TLS, readiness, OIDC discovery and JWKS OK")


def kb_check(p, tls, linked, client_id=None):
    health = call(p, tls, "kb", "/healthz")
    require(health.get("ready") is True and health.get("psina") is linked, "Unexpected PSina mode")
    call(p, tls, "kb", "/api/v1/pages", 401)
    call(p, tls, "kb", "/healthz", 403, headers={"Origin": p["issuer"]})
    if linked:
        a = call(p, tls, "kb", "/auth/psina/start", method="POST", headers={"Origin": p["kb"]})
        u = urlsplit(a.get("url", ""))
        q = parse_qs(u.query, keep_blank_values=True)
        require(u._replace(query="").geturl() == p["issuer"] + "/oidc/authorize"
                and q.get("redirect_uri") == [p["kb"] + "/callback"]
                and q.get("scope") == ["openid"] and q.get("response_type") == ["code"]
                and q.get("code_challenge_method") == ["S256"]
                and all(len(q.get(f, [])) == 1 and q[f][0] for f in
                        ("state", "nonce", "code_challenge", "client_id"))
                and (client_id is None or q["client_id"] == [client_id]), "Bad OIDC start")
        call(p, tls, "kb", "/backchannel", 400, "POST",
             {"Content-Type": "application/x-www-form-urlencoded"}, b"logout_token=invalid")
    print("SHARillA", "IPv4" if p.get("direct_ip") else "DNS", "TLS, anonymous 401, foreign Origin 403,",
          "OIDC start and invalid logout rejection OK" if linked else "local mode OK")


def registration(raw, subject):
    info = json.loads(raw)
    require(isinstance(info, dict) and set(info) == {"client_id", "client_secret"}, "Expected registration JSON")
    for value in info.values():
        require(isinstance(value, str) and re.fullmatch(r"[A-Za-z0-9_-]{43}", value)
                and base64.urlsafe_b64encode(base64.urlsafe_b64decode(value + "=")).decode() == value + "=",
                "Invalid registration value")
    require(info["client_id"] != info["client_secret"] and
            re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_-]{0,95}", subject), "Invalid reader or registration")
    return info["client_id"], info["client_secret"]


def render(p, unit):
    template = unit.replace(p["ip"] + ":8449", "192.168.10.23:8443").replace(
        p["kb"], "https://kb.studio.test:8443")
    require(hashlib.sha256(template.encode()).hexdigest() == UNIT_HASH, "Not the matching stock service unit")
    line = next(s for s in unit.splitlines() if s.startswith("ExecStart="))
    require("--listen " + p["ip"] + ":8449 " in line and "--origin " + p["kb"] + " " in line,
            "Unit does not match the LAN profile")
    return (f"[Service]\nEnvironmentFile={CFG}/binding.env\nExecStart=\n" + line +
            f" --issuer {p['issuer']} --client-secret-file {CFG}/client.secret --ca {CFG}/ca.pem\n")


def system(*args):
    subprocess.run(["/usr/bin/systemctl", *args], check=True, timeout=90)


def restart(p, tls, linked, cid=None):
    system("daemon-reload")
    system("restart", "sharilla.service")
    for n in range(40):
        try:
            kb_check(p, tls, linked, cid)
            return
        except ConnectionRefusedError:
            if n == 39:
                raise
            time.sleep(.25)


def private_file(path):
    s = path.lstat()
    require(stat.S_ISREG(s.st_mode) and not s.st_mode & 0o077 and s.st_uid == 0
            and s.st_nlink == 1 and 0 < s.st_size < 4096, "Expected root-only registration file")
    return path.read_bytes()


def write_new(path, data, gid, mode):
    with path.open("xb") as f:
        f.write(data)
        f.flush()
        os.fchown(f.fileno(), 0, gid)
        os.fchmod(f.fileno(), mode)


def change(args, p, tls, ca):
    require(sys.platform == "linux" and os.geteuid() == 0, "Ubuntu root required")
    import grp
    import platform
    release = platform.freedesktop_os_release()
    require(release["ID"] == "ubuntu" and release["VERSION_ID"] == "24.04"
            and platform.machine() == "x86_64", "Requires Ubuntu 24.04 x64")
    os.umask(0o077)
    gid = grp.getgrnam("sharilla").gr_gid
    for folder in (CFG.parent, UNIT.parent, DROP.parent):
        if folder == DROP.parent and not folder.exists():
            continue
        st = folder.lstat()
        require(stat.S_ISDIR(st.st_mode) and st.st_uid == 0 and not st.st_mode & 0o022,
                "Unexpected system directory")
    require(hashlib.sha256(Path("/usr/local/bin/sharilla").read_bytes()).hexdigest() == BINARY,
            "Unexpected executable")
    fragment = render(p, UNIT.read_text()).encode()
    existing = list(DROP.parent.glob("*.conf"))
    if args.mode == "disable":
        require(existing == [DROP] and not DROP.is_symlink() and DROP.read_bytes() == fragment,
                "Not our exact drop-in")
        require(DROP.samefile(CFG / "unit.conf"), "Unknown drop-in owner")
        DROP.unlink()
        restart(p, tls, False)
        print("Local only. Protected binding files retained. Disable this web client on PSina separately.")
        return
    require(not existing and not os.path.lexists(CFG), "Existing drop-in or credentials, refusing overwrite")
    require(args.registration and args.reader, "Missing --registration / --reader")
    cid, secret = registration(private_file(args.registration), args.reader)
    kb_check(p, tls, False)
    issuer_check(p, tls)
    CFG.mkdir()
    os.chown(CFG, 0, gid)
    os.chmod(CFG, 0o750)
    write_new(CFG / "binding.env",
              f"SHARILLA_PSINA_CLIENT={cid}\nSHARILLA_PSINA_READER={args.reader}\n".encode(), 0, 0o600)
    write_new(CFG / "client.secret", secret.encode(), gid, 0o640)
    write_new(CFG / "ca.pem", ca, gid, 0o640)
    if not DROP.parent.exists():
        DROP.parent.mkdir()
        os.chmod(DROP.parent, 0o755)
    temp = CFG / "unit.conf"
    write_new(temp, fragment, 0, 0o644)
    os.link(temp, DROP)
    try:
        restart(p, tls, True, cid)
    except BaseException:
        print("Enable failed. Removing owned drop-in. Credentials retained.", file=sys.stderr)
        if DROP.samefile(temp):
            DROP.unlink()
            restart(p, tls, False)
        raise
    print("Web client configured. Complete the interactive login and revocation tests.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=["plan", "issuer", "local", "check", "enable", "disable"])
    parser.add_argument("--ip", required=True)
    parser.add_argument("--zone", default="studio.test")
    parser.add_argument("--direct-ip", action="store_true", help="Client probe without DNS, still require DNS SAN")
    parser.add_argument("--ca", type=Path)
    parser.add_argument("--registration", type=Path)
    parser.add_argument("--reader")
    args = parser.parse_args()
    p = profile(args.ip, args.zone)
    if args.direct_ip:
        require(args.mode in ("check", "local", "issuer"), "--direct-ip is for client checks only")
        p["direct_ip"] = True
    if args.mode == "plan":
        print(json.dumps({**p, "callback": p["kb"] + "/callback",
                          "backchannel": p["kb"] + "/backchannel"}, indent=2))
        return
    require(args.ca, "Specify --ca with one public root certificate")
    ca = args.ca.read_bytes()
    require(re.fullmatch(rb"\s*-----BEGIN CERTIFICATE-----[A-Za-z0-9+/=\r\n]+-----END CERTIFICATE-----\s*", ca),
            "Expected one public CA PEM")
    tls = ssl.create_default_context(cadata=ca.decode("ascii"))
    tls.hostname_checks_common_name = False
    if args.mode in ("enable", "disable"):
        change(args, p, tls, ca)
    else:
        if args.mode in ("issuer", "check"):
            issuer_check(p, tls)
        if args.mode in ("local", "check"):
            kb_check(p, tls, args.mode == "check")


if __name__ == "__main__":
    try:
        main()
    except Refused as e:
        sys.exit("STOP: " + str(e))
    except Exception as e:
        sys.exit("STOP: " + type(e).__name__ + ". Check DNS, TLS, systemd and input files.")
