"""Local smoke test, no real residents, no global DNS edits or changes to systemd."""
import hashlib
import http.server
import importlib.util
import json
from pathlib import Path
import secrets
import socket
import ssl
import subprocess
import sys
import tarfile
import tempfile
import threading
import time
from unittest.mock import patch
import zipfile

spec = importlib.util.spec_from_file_location('pilot', Path(__file__).with_name('pilot.py'))
pilot = importlib.util.module_from_spec(spec)
spec.loader.exec_module(pilot)
root = Path(sys.argv[1]).absolute()
linux = root / 'SHARillA-LAN-Ubuntu-24.04-x64.tar.gz'
if not __debug__:
    sys.exit('Run without -O')
assert hashlib.sha256(linux.read_bytes()).hexdigest() == '6c409aaeaadda2facaf32e50c96cb76837375b9928e4dd72644dfb209cc6fc03'
with tarfile.open(linux) as archive:
    unit = archive.extractfile(linux.name[:-7] + '/sharilla.service').read().decode()
    program = archive.extractfile(linux.name[:-7] + '/sharilla').read()
    assert hashlib.sha256(program).hexdigest() == pilot.BINARY
if sys.platform == 'win32':
    win = root / 'SHARillA-LAN-Windows-x64.zip'
    assert hashlib.sha256(win.read_bytes()).hexdigest() == '78254abeacc2770f918a9061c3536bc288c040a8e2166b0c93f1dcabee875cee'
    with zipfile.ZipFile(win) as archive:
        program = archive.read('sharilla.exe')
        assert hashlib.sha256(program).hexdigest() == '03b40f77d9cc514fd59d277e125f98cf3aadbc1b2b62430daa50c5a8cdc258ed'


def refuses(fn, *args):
    try:
        fn(*args)
    except (pilot.Refused, ValueError, ssl.SSLError):
        return
    raise AssertionError('Expected rejection')


p = pilot.profile('192.168.56.10', 'studio.test')
for ip in ('127.0.0.1', '0.0.0.0', '::', '8.8.8.8', '172.32.0.1'):
    refuses(pilot.profile, ip, 'studio.test')
refuses(pilot.profile, p['ip'], 'test.invalid/%')
client, secret = secrets.token_urlsafe(32), secrets.token_urlsafe(32)
registration = json.dumps(dict(client_id=client, client_secret=secret))
assert pilot.registration(registration, 'artist_1') == (client, secret)
refuses(pilot.registration, registration, 'test\nEnvironment=X')
refuses(pilot.registration, registration, 'a' * 97)
refuses(pilot.registration, registration.replace(secret, 'bad'), 'artist')
base = unit.replace('192.168.10.23:8443', p['ip'] + ':8449').replace('kb.studio.test:8443', 'kb.studio.test:8449')
fragment = pilot.render(p, base)
assert ' --issuer https://psina.studio.test:8443 ' in fragment and secret not in fragment
refuses(pilot.render, p, unit)
refuses(pilot.render, p, base + 'Extra=1\n')
print('Package, stock unit, binding and invalid inputs OK')


class Issuer(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        meta = {k: profile['issuer'] + '/oidc/' + v for k, v in pilot.ENDPOINTS.items()}
        meta.update(issuer=profile['issuer'], backchannel_logout_supported=True,
                    backchannel_logout_session_supported=True, code_challenge_methods_supported=['S256'],
                    id_token_signing_alg_values_supported=['EdDSA'],
                    token_endpoint_auth_methods_supported=['client_secret_basic'])
        data = {'/.well-known/openid-configuration': meta, '/readyz': {},
                '/oidc/jwks': {'keys': [dict(kid='test', kty='OKP', crv='Ed25519', x='fixture')]}}
        if self.path not in data:
            self.send_error(404)
            return
        body = json.dumps(data[self.path]).encode()
        self.send_response(200)
        self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)


with tempfile.TemporaryDirectory() as d:
    d = Path(d)
    program_path = d / ('sharilla.exe' if sys.platform == 'win32' else 'sharilla')
    program_path.write_bytes(program)
    program_path.chmod(0o700)
    def openssl(*args):
        subprocess.run(['openssl', *args], cwd=d, capture_output=True, check=True)

    (d/'ext').write_text('subjectAltName=DNS:kb.studio.test,IP:127.0.0.1\nbasicConstraints=CA:FALSE\nextendedKeyUsage=serverAuth\n')
    openssl('req','-new','-newkey','rsa:2048','-nodes','-x509','-days','1','-subj','/CN=Pilot CA',
            '-addext','basicConstraints=critical,CA:TRUE','-keyout','ca.key','-out','ca.pem')
    openssl('req','-new','-newkey','rsa:2048','-nodes','-subj','/CN=kb.studio.test','-keyout','key','-out','csr')
    openssl('x509','-req','-in','csr','-CA','ca.pem','-CAkey','ca.key','-CAcreateserial','-days','1',
            '-extfile','ext','-out','server.pem')
    (d/'owner').write_text(secrets.token_urlsafe(32))
    (d/'secret').write_text(secret)
    server_ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    server_ctx.load_cert_chain(d/'server.pem', d/'key')
    tls = ssl.create_default_context(cafile=str(d/'ca.pem'))
    with http.server.HTTPServer(('127.0.0.1', 0), Issuer) as server:
        server.socket = server_ctx.wrap_socket(server.socket, server_side=True)
        with socket.socket() as sock:
            sock.bind(('127.0.0.1', 0))
            port = sock.getsockname()[1]
        profile = dict(ip='127.0.0.1', issuer='https://127.0.0.1:' + str(server.server_port),
                       kb='https://kb.studio.test:' + str(port))
        threading.Thread(target=server.serve_forever, daemon=True).start()
        pilot.issuer_check(profile, tls)
        refuses(pilot.issuer_check, profile, ssl.create_default_context())
        get = socket.getaddrinfo
        def lookup(host, *a, **kw):
            return get('127.0.0.1' if host in ('kb.studio.test','foreign.test') else host, *a, **kw)
        try:
            for linked in (False, True):
                args = [str(program_path), '--listen', '127.0.0.1:' + str(port), '--origin', profile['kb'],
                        '--db','kb.db','--files','files','--owner-key-file','owner',
                        '--tls-cert','server.pem','--tls-key','key']
                if linked:
                    args.extend(['--issuer', profile['issuer'], '--client-secret-file','secret','--ca','ca.pem'])
                env = {k:v for k,v in __import__('os').environ.items() if not k.startswith('SHARILLA_')}
                if linked:
                    env.update(SHARILLA_PSINA_CLIENT=client, SHARILLA_PSINA_READER='artist_1')
                with subprocess.Popen(args, cwd=d, env=env, stdout=subprocess.DEVNULL) as child:
                    try:
                        with patch.object(socket,'getaddrinfo', lookup):
                            for i in range(50):
                                try:
                                    pilot.kb_check(profile, tls, linked, client)
                                    break
                                except ConnectionRefusedError:
                                    if child.poll() is not None or i == 49:
                                        raise
                                    time.sleep(.1)
                            with patch.object(socket,'getaddrinfo', get):
                                pilot.kb_check(dict(profile, direct_ip=True), tls, linked, client)
                                refuses(pilot.kb_check, dict(profile,direct_ip=True,kb=profile['kb'].replace('kb.studio','foreign')), tls, linked)
                            refuses(pilot.kb_check, dict(profile,ip=p['ip']), tls, linked)
                            refuses(pilot.kb_check, dict(profile,kb=profile['kb'].replace('kb.studio','foreign')), tls, linked)
                            refuses(pilot.kb_check, profile, tls, not linked)
                            if linked:
                                refuses(pilot.kb_check, profile, tls, linked, 'wrong-client-id')
                    finally:
                        child.terminate()
                        child.wait(timeout=10)
        finally:
            server.shutdown()
print('PASS: real SHARillA, local TLS and simulated discovery. Login and systemd not covered.')
