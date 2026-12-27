"""Run in the disposable client network namespace with a real systemd service."""
import http.client
import json
import secrets
import socket
import ssl
import subprocess
import time
from pathlib import Path

host = 'kb.studio.test'
addr = ('192.168.58.23', 8451)
origin = 'https://' + host + ':8451'
ctx = ssl.create_default_context(cafile='ca.pem')
owner = Path('/etc/sharilla/owner.key').read_text().strip()


def call(path, token=None, data=None, status=200, method=None):
    raw = isinstance(data, bytes)
    headers = {'Origin': origin, 'Content-Type': 'application/octet-stream' if raw else 'application/json'}
    if token:
        headers['Authorization'] = 'Bearer ' + token
    body = data if raw or data is None else json.dumps(data).encode()
    client = http.client.HTTPSConnection(host, 8451, context=ctx, timeout=5)
    with socket.create_connection(addr, timeout=5) as conn:
        assert conn.getsockname()[0] == '192.168.58.24'
        client.sock = ctx.wrap_socket(conn, server_hostname=host)
        try:
            client.request(method or ('GET' if data is None else 'POST'), path, body, headers)
            r = client.getresponse()
            assert r.status == status, (path, status, r.status)
            assert r.getheader('Cache-Control') == 'no-store'
            result = r.read()
            if status >= 400:
                assert not result
            if result:
                return json.loads(result) if 'json' in r.getheader('Content-Type', '') else result
        finally:
            client.close()


def admin(**changes):
    call('/api/v1/admin', owner, changes, 204)


def login():
    return call('/auth/local', data=user)['session']


assert call('/healthz')['ready']
user = dict(login='anna', password=secrets.token_urlsafe(24))
admin(action='account', kind='member', **user)
admin(action='group', name='QA', permission='editor')
membership = dict(action='membership', login='anna', team='QA')
admin(**membership, add=True)
session = login()
pages = '/api/v1/pages'
stamp = call(pages, session)['spaces'][0]['stamp']
draft = dict(space_id='main', stamp=stamp, title='LAN pilot', base_revision=0, body='')
path = '/api/v1/drafts/' + call('/api/v1/drafts', session, draft)['id']
data = b'Ubuntu LAN archive check'
file_id = call(path + '/files?name=pilot.txt', session, data)['id']
draft['body'] = '![pilot](sharilla-file:' + file_id + ')'
call(path + '?version=1', session, draft, method='PUT')
page = pages + '/' + call(path + '/publish', session, {'version': 2})['id']
url = page + '/files/' + file_id
assert call(url, session) == data
subprocess.run(['systemctl', 'restart', 'sharilla'], check=True)
for attempt in range(50):
    try:
        assert call('/healthz')['ready']
        break
    except ConnectionRefusedError:
        time.sleep(0.2)
session = login()
assert call(page, session)['title'] == 'LAN pilot'
assert call(url, session) == data
admin(**membership, add=False)
call(page, session, status=404)
call(url, session, status=404)
admin(action='enabled', login='anna', enabled=False)
call(url, session, status=401)
assert call(url, owner) == data
print('TLS from 192.168.58.24, publication, restart, attachment, ACL 404, session 401, owner OK')
