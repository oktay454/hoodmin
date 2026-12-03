#!/usr/bin/python3
"""Isolated QA: packaged network listener, proxy CIDRs and one remote Nginx.
Usage: python3 tests/test_network_listener.py /absolute/path/hoodmin.deb
Uses temporary files and unused ports; never installs the package or changes services.
Requires existing nginx, openssl, dpkg-deb and a non-loopback IPv4 address.
"""
import gzip
import ipaddress
import json
from pathlib import Path
import shutil
import socket
import ssl
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request

PACKAGE = Path(sys.argv[1]).resolve()
ADDRESS = next(value for value in subprocess.check_output(['hostname', '-I'], text=True).split()
	if isinstance(ipaddress.ip_address(value), ipaddress.IPv4Address)
	and not ipaddress.ip_address(value).is_loopback)
for tool in ['nginx', 'openssl', 'dpkg-deb']:
	assert shutil.which(tool), f'Missing QA tool: {tool}'
CLIENT = urllib.request.build_opener(urllib.request.ProxyHandler({}))
PROCESSES = []

def port():
	with socket.socket() as listener:
		listener.bind(('0.0.0.0', 0))
		return listener.getsockname()[1]

def request(url, headers=None, context=None):
	opener = CLIENT if context is None else urllib.request.build_opener(
		urllib.request.ProxyHandler({}), urllib.request.HTTPSHandler(context=context))
	try:
		response = opener.open(urllib.request.Request(url, headers=headers or {}), timeout=2)
	except urllib.error.HTTPError as error:
		response = error
	with response:
		return response.status, response.read()

def wait(url, expected, context=None):
	for _ in range(40):
		try:
			if request(url, context=context)[0] == expected:
				return
		except OSError:
			pass
		time.sleep(.1)
	raise AssertionError(f'{url} did not return {expected}')

def stop(process):
	if process.poll() is None:
		process.terminate()
		try:
			process.wait(timeout=5)
		except subprocess.TimeoutExpired:
			process.kill()
			process.wait()

with tempfile.TemporaryDirectory(prefix='hoodmin-network-qa-') as temporary:
	work = Path(temporary)
	try:
		root = work / 'package'
		subprocess.run(['dpkg-deb', '-x', PACKAGE, root], check=True)
		binary = root / 'usr/bin/hoodmin'
		cli = root / 'usr/bin/hoodmin-cli'
		static = root / 'usr/share/hoodmin/web'
		examples = root / 'usr/share/doc/hoodmin/examples'
		assert '--trusted-proxy' in subprocess.check_output([cli, 'config', 'set', '--help'], text=True)
		config = work / 'hoodmin.json'
		config.touch(mode=0o600)
		backend_port, frontend_port, redirect_port = port(), port(), port()
		data = {'listen': f'{ADDRESS}:{backend_port}', 'trusted_proxies': [ADDRESS],
			'public_origin': f'https://localhost:{frontend_port}',
			'master_key_file': str(work / 'master.key'),
			'web': {'serve_static': True, 'directory': str(static)}}

		def start_backend():
			config.write_text(json.dumps(data))
			log = (work / 'hoodmin.log').open('ab')
			process = subprocess.Popen([binary, '--config', config], stdin=subprocess.DEVNULL, stdout=log, stderr=log)
			log.close()
			PROCESSES.append(process)
			return process

		backend = start_backend()
		summary = json.loads(subprocess.check_output([cli, '--config', config, 'config', 'show'], text=True))
		assert summary['trusted_proxies'] == [ADDRESS] and summary['listen'] == data['listen']
		wait(f'http://{ADDRESS}:{backend_port}/healthz', 200)
		assert request(f'http://{ADDRESS}:{backend_port}/signin')[0] == 200
		print('PASS: packaged service binds the container network address', flush=True)

		subprocess.run(['openssl', 'req', '-x509', '-newkey', 'rsa:2048', '-noenc', '-days', '1',
			'-subj', '/CN=localhost', '-addext', 'subjectAltName=DNS:localhost',
			'-out', work / 'server.crt', '-keyout', work / 'server.key'],
			check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
		context = ssl.create_default_context(cafile=str(work / 'server.crt'))

		for mode, name in [('proxy', 'nginx-hoodmin-remote.conf'), ('static', 'nginx-hoodmin-static-remote.conf')]:
			file = examples / name
			text = file.read_text() if file.exists() else gzip.decompress(file.with_suffix(file.suffix + '.gz').read_bytes()).decode()
			text = text.replace('listen 80;', f'listen 127.0.0.1:{redirect_port};')
			text = text.replace('listen 443 ssl;', f'listen 127.0.0.1:{frontend_port} ssl;')
			text = text.replace('/etc/letsencrypt/live/hoodmin.example.com/fullchain.pem', str(work / 'server.crt'))
			text = text.replace('/etc/letsencrypt/live/hoodmin.example.com/privkey.pem', str(work / 'server.key'))
			text = text.replace('http://192.0.2.20:3080', f'http://{ADDRESS}:{backend_port}')
			text = text.replace('/usr/share/hoodmin/web', str(static))
			nginx_config = work / 'nginx.conf'
			prefix = f'daemon off; master_process off; user root; pid {work}/nginx.pid; error_log {work}/nginx-error.log;\nevents {{ worker_connections 64; }}\nhttp {{ access_log {work}/nginx-access.log;'
			for kind in ['client_body', 'proxy', 'fastcgi', 'uwsgi', 'scgi']:
				prefix += f' {kind}_temp_path {work}/{kind};'
			nginx_config.write_text(prefix + '\n' + text + '\n}\n')
			subprocess.run(['nginx', '-t', '-p', str(work), '-c', nginx_config], check=True, capture_output=True)
			if mode == 'static':
				stop(backend)
				data['web']['serve_static'] = False
				backend = start_backend()
				wait(f'http://{ADDRESS}:{backend_port}/healthz', 200)
				assert request(f'http://{ADDRESS}:{backend_port}/signin')[0] == 404
			nginx = subprocess.Popen(['nginx', '-p', str(work), '-c', nginx_config],
				stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
			PROCESSES.append(nginx)
			wait(f'https://localhost:{frontend_port}/healthz', 200, context)
			assert request(f'https://localhost:{frontend_port}/signin', context=context)[0] == 200
			status, body = request(f'https://localhost:{frontend_port}/api/status', context=context)
			assert status == 503 and json.loads(body)['ready'] is False
			if mode == 'static':
				stop(backend)
				assert request(f'https://localhost:{frontend_port}/signin', context=context)[0] == 200
			stop(nginx)
			print(f'PASS: one HTTPS Nginx proxies directly to Hoodmin ({mode})', flush=True)

		stop(backend)
		data['listen'] = f'0.0.0.0:{backend_port}'
		data['trusted_proxies'] = ['192.0.2.254' if ADDRESS != '192.0.2.254' else '192.0.2.253']
		backend = start_backend()
		wait(f'http://127.0.0.1:{backend_port}/healthz', 200)
		assert request(f'http://{ADDRESS}:{backend_port}/healthz', {'X-Real-IP': data['trusted_proxies'][0]})[0] == 200
		stop(backend)
		print('PASS: direct network and loopback clients work outside the proxy list', flush=True)

		data['trusted_proxies'] = []
		backend = start_backend()
		wait(f'http://{ADDRESS}:{backend_port}/healthz', 200)
		stop(backend)
		print('PASS: network listener starts with an empty proxy list', flush=True)

		data['trusted_proxies'] = [str(ipaddress.ip_network(f'{ADDRESS}/24', strict=False)), '2001:db8::/64']
		backend = start_backend()
		wait(f'http://{ADDRESS}:{backend_port}/healthz', 200)
		summary = json.loads(subprocess.check_output([cli, '--config', config, 'config', 'show'], text=True))
		assert summary['trusted_proxies'] == data['trusted_proxies']
		stop(backend)
		print('PASS: packaged service and CLI accept IPv4/IPv6 CIDR configuration', flush=True)
	finally:
		for process in reversed(PROCESSES):
			stop(process)
