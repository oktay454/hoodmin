#!/usr/bin/python3
"""QA-only native ACME integration against a separately supplied Pebble binary.
No public CA requests, package installation or persistent system configuration.
"""
import http.server
import json
import os
from pathlib import Path
import socket
import ssl
import subprocess
import tempfile
import threading
import time
import urllib.request

ROOT = Path(__file__).resolve().parents[1]
PEBBLE = Path(os.environ['HOODMIN_QA_PEBBLE']).resolve()
assert PEBBLE.is_file()

def unused_port():
	with socket.socket() as listener:
		listener.bind(('127.0.0.1', 0))
		return listener.getsockname()[1]

proofs = {}
hits = []
class Challenge(http.server.BaseHTTPRequestHandler):
	def log_message(self, *args):
		pass
	def do_POST(self):
		assert self.path == '/qa-present'
		data = json.loads(self.rfile.read(min(int(self.headers['Content-Length']), 2048)))
		proofs[data['token']] = data['proof']
		self.send_response(204)
		self.end_headers()
	def do_GET(self):
		token = self.path.removeprefix('/.well-known/acme-challenge/')
		if token not in proofs:
			self.send_error(404)
			return
		hits.append(token)
		body = proofs[token].encode()
		self.send_response(200)
		self.send_header('Content-Type', 'text/plain')
		self.send_header('Content-Length', str(len(body)))
		self.end_headers()
		self.wfile.write(body)

(ROOT / 'work').mkdir(exist_ok=True)
with tempfile.TemporaryDirectory(prefix='native-acme.', dir=ROOT / 'work') as temporary:
	work = Path(temporary)
	work.chmod(0o700)
	key, cert = work/'tls.key', work/'tls.crt'
	subprocess.run(['openssl', 'req', '-x509', '-newkey', 'rsa:2048', '-nodes', '-days', '1',
		'-subj', '/CN=localhost', '-addext', 'subjectAltName=DNS:localhost,IP:127.0.0.1',
		'-keyout', str(key), '-out', str(cert)], check=True, capture_output=True)
	challenge = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Challenge)
	thread = threading.Thread(target=challenge.serve_forever, daemon=True)
	thread.start()
	port, admin = unused_port(), unused_port()
	config = work/'pebble.json'
	config.write_text(json.dumps({'pebble':{
		'listenAddress':f'127.0.0.1:{port}', 'managementListenAddress':f'127.0.0.1:{admin}',
		'certificate':str(cert), 'privateKey':str(key), 'httpPort':challenge.server_port,
		'tlsPort':unused_port(), 'domainBlocklist':['blocked-domain.example'],
		'retryAfter':{'authz':1,'order':1},
		'profiles':{'default':{'description':'Hoodmin isolated QA','validityPeriod':7776000}},
	}}))
	env = dict(os.environ, PEBBLE_VA_NOSLEEP='1', PEBBLE_WFE_NONCEREJECT='10', PEBBLE_AUTHZREUSE='0')
	env.pop('PEBBLE_VA_ALWAYS_VALID', None)
	log = work/'pebble.log'
	with log.open('wb') as output:
		process = subprocess.Popen([str(PEBBLE), '-config', str(config)], env=env, stdout=output, stderr=output)
		try:
			context = ssl.create_default_context(cafile=str(cert))
			directory = f'https://localhost:{port}/dir'
			for _ in range(100):
				try:
					with urllib.request.urlopen(directory, context=context, timeout=1) as response:
						assert response.status == 200
					break
				except OSError:
					assert process.poll() is None, log.read_text()[-2000:]
					time.sleep(.1)
			else:
				raise AssertionError('Pebble did not become ready')
			env.update(HOODMIN_QA_ACME_ROOT=str(cert), HOODMIN_QA_ACME_DIRECTORY=directory,
				HOODMIN_QA_CHALLENGE=f'http://127.0.0.1:{challenge.server_port}')
			subprocess.run(['cargo', 'test', '--locked', '--lib', 'pebble_issuance_restart_cache_renewal_and_contact_update',
				'--', '--ignored', '--nocapture'], cwd=ROOT, env=env, check=True, timeout=180)
			assert len(set(hits)) >= 2, 'Independent CA must actually fetch HTTP-01 proofs for issuance and renewal'
			print('PASS: Pebble verified actual HTTP-01 responses, restart, cached account/certificate, ARI, renewal, PFX and contact update', flush=True)
		except BaseException:
			print(log.read_text()[-4000:])
			raise
		finally:
			process.terminate()
			process.wait(timeout=10)
			challenge.shutdown()
			challenge.server_close()
