#!/usr/bin/env python3
"""Verify real npm optional-dependency selection against local release tarballs."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
from http.cookiejar import CookieJar
import json
import os
from pathlib import Path
import platform
import subprocess
import sys
import tarfile
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, unquote, urlparse
from urllib.request import HTTPCookieProcessor, ProxyHandler, Request, build_opener

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('artifacts', type=Path)
parser.add_argument('--local-only', action='store_true', help='Allow an archive set limited to the current platform')
parser.add_argument('--receipt', type=Path, help='Write the verified package identities and startup results as JSON')
parser.add_argument('--verify-agent', action='store_true', help='Verify the installed MCP and JSON agent interface')
args = parser.parse_args()
artifacts = args.artifacts.resolve()
packages = {}
for path in artifacts.glob('*.tgz'):
    with tarfile.open(path, 'r:gz') as tar:
        manifest = json.load(tar.extractfile('package/package.json'))
    packages[manifest['name']] = (manifest, path, hashlib.sha1(path.read_bytes()).hexdigest())
base = '@silverenternal/model-maven'
assert base in packages, 'launcher tarball missing'
if not args.local_only:
    assert set(packages[base][0]['optionalDependencies']) <= set(packages), 'platform tarballs missing'


def verify_web(executable, directory, env):
    # The installed native executable must serve its own browser assets even
    # when frontend development tools are absent from the child process PATH.
    minimal = {**env, 'PATH': str(directory)}
    client = build_opener(ProxyHandler({}), HTTPCookieProcessor(CookieJar()))
    with ThreadPoolExecutor(max_workers=1) as reader, subprocess.Popen(
        [str(executable), '--json', 'web', '--no-open'], cwd=directory,
        env=minimal, stdout=subprocess.PIPE, text=True,
    ) as child:
        try:
            ready = json.loads(reader.submit(child.stdout.readline).result(timeout=15))
            assert ready['status'] == 'ready'
            origin = ready['data']['origin']
            launch = urlparse(ready['data']['url'])
            assert launch.scheme == 'http' and launch.hostname == '127.0.0.1'
            assert origin == f'http://{launch.netloc}'
            with client.open(origin, timeout=10) as response:
                assert b'/workbench.js' in response.read()
            with client.open(origin + '/workbench.js', timeout=10) as response:
                assert b'Design your model' in response.read()
            with client.open(origin + '/workbench.css', timeout=10) as response:
                assert b'.workbench' in response.read()
            token = parse_qs(launch.fragment)['session'][0]
            bootstrap = Request(origin + '/api/session', data=json.dumps({'token': token}).encode(),
                                headers={'Origin': origin, 'Content-Type': 'application/json'})
            with client.open(bootstrap, timeout=10) as response:
                assert response.status == 204
            with client.open(origin + '/api/workspace', timeout=10) as response:
                workspace = json.load(response)
                assert workspace['status'] == 'success'
                assert workspace['data']['graph']['nodes'] == []
        finally:
            child.terminate()
            try:
                child.wait(timeout=10)
            except subprocess.TimeoutExpired:
                child.kill()
                child.wait()


def verify_agent(executable, directory, env):
    from verify_ai_v12_public_api import Client, content

    restricted = {**env, 'PATH': str(directory), 'MODEL_MAVEN_AI': '0'}
    program = [str(executable)]
    with Client(program, restricted, directory) as client:
        catalog = client.request('tools/list', {})
        assert any(tool['name'] == 'maven_snapshot' for tool in catalog['tools'])
        assert all(tool['name'] != 'maven_edit' for tool in catalog['tools'])
        snapshot = client.call('maven_snapshot')
        assert content(snapshot)['graph']['nodes'] == []
    cli = subprocess.run(program + ['agent', 'call', 'maven_snapshot'], text=True, cwd=directory,
                         env=restricted, input='{}\n', capture_output=True, check=True, timeout=15)
    assert json.loads(cli.stdout) == snapshot


class Registry(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass
    def do_GET(self):
        route = unquote(urlparse(self.path).path).lstrip('/')
        if route.startswith('tarballs/'):
            name = route.removeprefix('tarballs/')
            item = next((p for _, p, _ in packages.values() if p.name == name), None)
            if item:
                body, content_type = item.read_bytes(), 'application/octet-stream'
            else:
                self.send_error(404); return
        elif route in packages:
            manifest, path, sha1 = packages[route]
            version = manifest['version']
            data = dict(manifest, dist={'tarball': f'http://127.0.0.1:{self.server.server_port}/tarballs/{path.name}', 'shasum': sha1})
            body = json.dumps({'name': route, 'dist-tags': {'latest': version}, 'versions': {version: data}}).encode()
            content_type = 'application/json'
        else:
            self.send_error(404); return
        self.send_response(200)
        self.send_header('Content-Type', content_type)
        self.send_header('Content-Length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)

server = ThreadingHTTPServer(('127.0.0.1', 0), Registry)
threading.Thread(target=server.serve_forever, daemon=True).start()
try:
    with tempfile.TemporaryDirectory(prefix='maven-npm-verify-') as tmp:
        env = dict(os.environ, npm_config_registry=f'http://127.0.0.1:{server.server_port}', npm_config_cache=str(Path(tmp) / 'cache'))
        subprocess.run(['npm', 'install', base, '--ignore-scripts', '--no-audit', '--no-fund'],
                       cwd=tmp, env=env, check=True, timeout=120, shell=sys.platform == 'win32')
        installed = Path(tmp) / 'node_modules' / '@silverenternal'
        cpu = {'x86_64': 'x64', 'amd64': 'x64', 'aarch64': 'arm64', 'arm64': 'arm64'}[platform.machine().lower()]
        expected = f'model-maven-{sys.platform}-{cpu}'
        actual = {p.name for p in installed.glob('model-maven-*') if p.is_dir()}
        assert actual == {expected}, f'expected {expected}, installed {actual}'
        ext = '.cmd' if sys.platform == 'win32' else ''
        binaries = Path(tmp) / 'node_modules' / '.bin'
        for command in ('m-model', 'm-model-tui'):
            version = subprocess.check_output([str(binaries / (command + ext)), '--version'], env=env,
                                              text=True, timeout=30, shell=sys.platform == 'win32').strip()
            assert version == f"{command} {packages[base][0]['version']}", version
            print(version)
        package = installed / expected
        assert (package / 'THIRD_PARTY_NOTICES' / 'Web.txt').is_file()
        executable = package / 'bin' / ('m-model.exe' if sys.platform == 'win32' else 'm-model')
        verify_web(executable, Path(tmp), env)
        verified = ['npm_optional_dependency', 'native_binary_versions',
                    'embedded_web_without_frontend_tools', 'local_session', 'empty_workspace']
        if args.verify_agent:
            verify_agent(executable, Path(tmp), env)
            verified.extend(['mcp_stdio', 'json_cli_parity'])
        print(f'npm selected and started {expected}')
        if args.receipt:
            identities = {}
            for name in (base, f'@silverenternal/{expected}'):
                metadata, archive, _ = packages[name]
                identities[name] = {'version': metadata['version'], 'sha256': hashlib.sha256(archive.read_bytes()).hexdigest(),
                                    'source_checkouts': metadata['modelMaven'].get('sourceCheckouts')}
            args.receipt.write_text(json.dumps({
                'status': 'passed', 'platform': sys.platform, 'cpu': cpu, 'native_package': expected,
                'packages': identities, 'verified': verified,
            }, indent=2) + '\n', encoding='utf-8')
finally:
    server.shutdown()
