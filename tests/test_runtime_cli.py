#!/usr/bin/python3
"""Fresh, isolated QA only: native CLI, verified PostgreSQL TLS and HTTP recovery.
Never run on a configured panel. Requires existing Debian QA tools. Uses a temporary HTTPS certificate.
"""
import hashlib
import json
import os
from pathlib import Path
import pwd
import secrets
import shutil
import signal
import ssl
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request

ROOT = Path(__file__).resolve().parents[1]
CLUSTER = 'hoodmin-runtime-qa'
PORT = '55440'
ORIGIN = 'https://localhost:3459'
CONFIG = Path('/etc/hoodmin/hoodmin.json')
OWNER = Path('/root/hoodmin-first-owner.json')
PATHS = [Path('/etc/hoodmin'), Path('/var/lib/hoodmin'), Path('/usr/share/hoodmin'), Path('/var/lib/hoodmin-upgrade')]
BINARIES = [Path('/usr/bin/hoodmin'), Path('/usr/bin/hoodmin-cli')]
assert all(not p.exists() for p in [*PATHS, *BINARIES, OWNER]), 'Use an unused QA installation'
assert not Path('/etc/postgresql/17', CLUSTER).exists()
try:
	pwd.getpwnam('hoodmin')
	raise AssertionError('Test system account already exists')
except KeyError:
	pass
(ROOT / 'work').mkdir(exist_ok=True)
WORK = Path(tempfile.mkdtemp(prefix='runtime-cli.', dir=ROOT / 'work'))
WORK.chmod(0o700)
TLS = WORK / 'tls'
ENV = dict(os.environ, SSL_CERT_FILE=str(TLS / 'ca.crt'))
ENV.pop('DATABASE_URL', None)
ENV.pop('VHM_MASTER_KEY_FILE', None)
LOG = WORK / 'service.log'
PROCESSES = []
CREATED = False
NOTIFICATION_FIXTURE = None

def check(value, message):
	assert value, message
	print('PASS:', message, flush=True)

def run(args, expected=0, **kwargs):
	result = subprocess.run([str(a) for a in args], text=True, capture_output=True, **kwargs)
	if args[0] == 'cargo' and result.returncode:
		print(result.stdout[-4000:], flush=True)
	assert (result.returncode == 0) == (expected == 0), (args[0:3], result.stderr[-1500:])
	return result

def private(path, text):
	path.write_text(text)
	path.chmod(0o600)
	return path

def cli(*args, expected=0):
	return run([BINARIES[1], '--config', CONFIG, *args], expected=expected, env=ENV)

def request(path, data=None, headers=None):
	try:
		response = urllib.request.urlopen(urllib.request.Request(ORIGIN + path, data=data, headers=headers or {}), context=CONTEXT, timeout=8)
	except urllib.error.HTTPError as error:
		response = error
	with response:
		return response.status, response.read().decode()

def wait_ready(ready=True, stable_seconds=0):
	stable_since = None
	expected = 200 if ready else 503
	for _ in range(80 if stable_seconds else 35):
		try:
			code, _ = request('/readyz')
			if code == expected:
				stable_since = stable_since or time.monotonic()
				if time.monotonic()-stable_since >= stable_seconds:
					return
			else:
				stable_since = None
			detail = f'HTTP {code}'
		except OSError as error:
			detail = str(error)
		time.sleep(.5)
	raise AssertionError(f'Expected HTTP {expected} from /readyz, last result: {detail}')


def api(*args, expected=0, bot=None):
	prefix = ['api', '--origin', ORIGIN, '--session-file', str(WORK / ('bot-session.json' if bot else 'session.json'))]
	if bot:
		prefix += ['--token-file', str(bot)]
	return cli(*prefix, *args, expected=expected)

def sql(text):
	return run(['runuser', '-u', 'postgres', '--', 'psql', '-X', '-p', PORT, '-d', 'postgres', '-v', 'ON_ERROR_STOP=1'], input=text).stdout

try:
	TLS.mkdir(mode=0o700)
	run(['openssl', 'req', '-x509', '-newkey', 'rsa:2048', '-nodes', '-days', '1',
		'-subj', '/CN=Hoodmin runtime QA CA', '-addext', 'keyUsage=critical,keyCertSign,cRLSign', '-keyout', TLS / 'ca.key', '-out', TLS / 'ca.crt'])
	run(['openssl', 'req', '-new', '-newkey', 'rsa:2048', '-nodes', '-subj', '/CN=localhost',
		'-keyout', TLS / 'server.key', '-out', TLS / 'server.csr'])
	extensions = TLS / 'server.ext'
	extensions.write_text('subjectAltName=DNS:localhost\nextendedKeyUsage=serverAuth\n')
	run(['openssl', 'x509', '-req', '-days', '1', '-in', TLS / 'server.csr', '-CA', TLS / 'ca.crt',
		'-CAkey', TLS / 'ca.key', '-CAcreateserial', '-extfile', extensions, '-out', TLS / 'server.crt'])
	CONTEXT = ssl.create_default_context(cafile=str(TLS / 'ca.crt'))
	for path in PATHS:
		path.mkdir(mode=0o755)
	shutil.copytree(ROOT / 'migrations', PATHS[2] / 'migrations')
	shutil.copytree(ROOT / 'crates/manager/web', PATHS[2] / 'web')
	for binary in BINARIES:
		shutil.copy2(ROOT / 'target/release' / binary.name, binary)
	shutil.copy2(ROOT / 'deploy/hoodmin.json', CONFIG)
	shutil.copy2(ROOT / 'deploy/upgrade.json', PATHS[0] / 'upgrade.json')
	(PATHS[0] / 'upgrade.json').chmod(0o600)
	postinst=WORK/'postinst';postinst.write_text((ROOT/'debian/hoodmin.postinst').read_text().split('#DEBHELPER#')[0]);run(['sh',postinst,'configure',''])
	dependencies = next(l for l in (ROOT / 'debian/control').read_text().splitlines() if l.startswith('Depends:')).removeprefix('Depends:').split(',')
	dependencies = [dependency.strip().split()[0] for dependency in dependencies]
	check('postgresql-client' in dependencies and 'postgresql' not in dependencies, 'PostgreSQL client is mandatory for migration backups; the server remains independent')
	log = LOG.open('wb')
	server = subprocess.Popen(['runuser', '-u', 'hoodmin', '--', str(BINARIES[0]), '--config', str(CONFIG), '--listen', '127.0.0.1:3108'], stdout=log, stderr=log, start_new_session=True)
	PROCESSES.append(server)
	nginx = WORK / 'nginx.conf'
	nginx.write_text(f'''pid {WORK}/nginx.pid;
error_log {WORK}/nginx.log;
events {{}}
http {{
	access_log off;
	server {{
		listen 127.0.0.1:3459 ssl;
		server_name localhost;
		ssl_certificate "{TLS}/server.crt";
		ssl_certificate_key "{TLS}/server.key";
		location / {{
			proxy_pass http://127.0.0.1:3108;
			proxy_http_version 1.1;
			proxy_set_header Connection "";
			proxy_buffering off;
			proxy_read_timeout 60s;
			proxy_set_header Host $host;
			proxy_set_header X-Real-IP $remote_addr;
			proxy_set_header X-Forwarded-For $remote_addr;
		}}
	}}
}}
''')
	run(['nginx', '-t', '-c', nginx])
	proxy = subprocess.Popen(['nginx', '-c', str(nginx), '-g', 'daemon off;'], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
	PROCESSES.append(proxy)
	wait_ready(False)
	check(request('/healthz')[0] == 200 and request('/signin')[0] == 200 and request('/assets/app.css')[0] == 200, 'Unconfigured service stays alive and serves the static SPA shell')
	check('database_url' not in request('/signin')[1] and '/var/' not in request('/signin')[1], 'Browser error does not disclose configuration details')

	cli('config', 'web', '--serve-static', 'false')
	for _ in range(50):
		if request('/signin')[0] == 404: break
		time.sleep(.2)
	check(request('/signin')[0] == 404 and request('/assets/spa.js')[0] == 404 and request('/api/manage/me')[0] == 503, 'Web mode reloads independently of absent database')
	cli('config', 'web', '--serve-static', 'true')
	for _ in range(50):
		if request('/signin')[0] == 200: break
		time.sleep(.2)
	check(request('/signin')[0] == 200, 'Built-in static serving recovers without database initialization')
	run(['pg_createcluster', '17', CLUSTER, '--port', PORT])
	CREATED = True
	ca = WORK / 'db-ca.crt'
	run(['openssl', 'req', '-x509', '-newkey', 'rsa:2048', '-nodes', '-days', '1', '-subj', '/CN=Hoodmin QA CA', '-keyout', WORK / 'db-ca.key', '-out', ca])
	run(['openssl', 'req', '-new', '-newkey', 'rsa:2048', '-nodes', '-subj', '/CN=localhost', '-keyout', WORK / 'db.key', '-out', WORK / 'db.csr'])
	(WORK / 'extensions').write_text('subjectAltName=DNS:localhost\n')
	run(['openssl', 'x509', '-req', '-days', '1', '-in', WORK / 'db.csr', '-CA', ca, '-CAkey', WORK / 'db-ca.key', '-CAcreateserial', '-extfile', WORK / 'extensions', '-out', WORK / 'db.crt'])
	pgdata = Path('/var/lib/postgresql/17') / CLUSTER
	for name in ['db.key', 'db.crt']:
		shutil.copy2(WORK / name, pgdata / name)
		run(['chown', 'postgres:postgres', pgdata / name])
		(pgdata / name).chmod(0o600)
	Path('/etc/postgresql/17', CLUSTER, 'conf.d/hoodmin-qa.conf').write_text(f"ssl=on\nssl_cert_file='{pgdata}/db.crt'\nssl_key_file='{pgdata}/db.key'\n")
	run(['pg_ctlcluster', '--skip-systemctl-redirect', '17', CLUSTER, 'start'])
	admin_password, app_password = secrets.token_urlsafe(24), secrets.token_urlsafe(24)
	sql(f"ALTER ROLE postgres PASSWORD '{admin_password}';")
	shutil.copy2(ca, PATHS[0] / 'db-ca.crt')
	(PATHS[0] / 'db-ca.crt').chmod(0o644)
	query = f'?sslmode=verify-full&sslrootcert={PATHS[0]}/db-ca.crt'
	app_url = f'postgresql://hoodmin:{app_password}@localhost:{PORT}/hoodmin{query}'
	admin_url = f'postgresql://postgres:{admin_password}@localhost:{PORT}/postgres{query}'
	app_file = private(WORK / 'app.url', app_url)
	admin_file = private(WORK / 'admin.url', admin_url)
	cli('config', 'set', '--database-url-file', app_file, '--public-origin', ORIGIN, '--listen', '127.0.0.1:3108')
	check(app_password not in cli('config', 'show').stdout, 'CLI configuration output redacts the database password')
	cli('database', 'init', '--admin-url-file', admin_file)
	cli('database', 'init', '--admin-url-file', admin_file)

	admin_upgrade=private(WORK/'upgrade-admin.url',admin_url.replace('/postgres?','/hoodmin?'))
	cli('upgrade','--configure','--admin-url-file',admin_upgrade)
	policy_path = PATHS[0] / 'upgrade.json'
	policy = json.loads(policy_path.read_text())
	check(policy['admin_url'] == admin_upgrade.read_text() and 'admin_url_file' not in policy,
		'Upgrade configure imports the administrator URL into the protected policy')
	admin_upgrade.unlink()
	cli('upgrade','--configure')
	cli('upgrade')
	check(json.loads(cli('upgrade','--status').stdout)['phase']=='ready','Upgrade worker validates current schema before API readiness')
	if os.environ.get('HOODMIN_QA_NATIVE_ACME') == '1':
		run(['cargo','test','--locked','--lib','database_checkpoint_lease_tenant_and_rotation','--','--ignored'],
			env=dict(ENV, HOODMIN_QA_CONFIG=str(CONFIG)))
		wait_ready(stable_seconds=12)
		check(True, 'Native ACME checkpoints enforce leases, tenant isolation, encryption and key rotation')
		run(['cargo','test','--locked','--lib','certificate_cleanup_restores_before_apply_and_recovers_old_jobs','--','--ignored'],
			env=dict(ENV,HOODMIN_QA_CONFIG=str(CONFIG),HOODMIN_QA_WORK=str(WORK)))
		check(True, 'AutoSign restores HTTP-01 before PFX apply and recovers already deployed certificates without new CA orders')


	check(run(['runuser','-u','hoodmin','--','cat',policy_path],expected=1).returncode != 0,
		'Web account cannot read the inline upgrade administrator credentials')
	legacy = private(WORK / 'legacy-upgrade.url', policy['admin_url'])
	legacy_policy = dict(policy)
	legacy_policy['admin_url_file'] = str(legacy)
	del legacy_policy['admin_url']
	private(policy_path, json.dumps(legacy_policy))
	cli('upgrade')
	converted = json.loads(policy_path.read_text())
	check(converted['admin_url'] == policy['admin_url'] and 'admin_url_file' not in converted,
		'Legacy administrator file reference is imported atomically into upgrade.json')
	legacy.unlink()
	cli('upgrade')
	check(json.loads(cli('upgrade','--status').stdout)['phase']=='ready',
		'Upgrade remains ready after both imported administrator files are removed')
	proxy_config = WORK / 'proxy-config.json'
	proxy_command = [BINARIES[1], '--config', proxy_config, 'config', 'set',
		'--database-url-file', app_file, '--public-origin', ORIGIN, '--listen', '0.0.0.0:3080',
		'--key-file', WORK / 'proxy-master.key']
	proxies = ['10.0.3.0/24', '2001:db8::/64', '192.0.2.10']
	arguments = [value for proxy in proxies for value in ['--trusted-proxy', proxy]]
	run(proxy_command + arguments, env=ENV)
	summary = json.loads(run([BINARIES[1], '--config', proxy_config, 'config', 'show'], env=ENV).stdout)
	check(summary['trusted_proxies'] == proxies, 'CLI stores mixed IPv4/IPv6 CIDRs and individual IPs')
	run(proxy_command + ['--clear-trusted-proxies'], env=ENV)
	summary = json.loads(run([BINARIES[1], '--config', proxy_config, 'config', 'show'], env=ENV).stdout)
	check(summary['trusted_proxies'] == [] and summary['listen'] == '0.0.0.0:3080',
		'CLI clears trusted proxies while keeping a network listener')
	run(['runuser','-u','hoodmin','--',BINARIES[1],'database','check'],env=ENV)
	local_config = json.loads(CONFIG.read_text())
	local_key=Path('/var/lib/hoodmin/local-master.key')
	local_key.write_bytes(secrets.token_bytes(32));local_key.chmod(0o600);run(['chown','hoodmin:hoodmin',local_key]);local_config['master_key_file']=str(local_key)
	local_config['database_url'] = f'postgresql:///hoodmin_local?host=/var/run/postgresql&port={PORT}&user=hoodmin'
	local_file = private(PATHS[0] / 'local-test.json', json.dumps(local_config))
	run(['chown', 'root:hoodmin', local_file])
	local_file.chmod(0o640)
	run([BINARIES[1], '--config', local_file, 'database', 'init', '--local'], env=ENV)
	run(['runuser', '-u', 'hoodmin', '--', BINARIES[1], '--config', local_file, 'database', 'check'], env=ENV)
	run([BINARIES[1], '--config', local_file, 'keys', 'status'], env=ENV)
	run([BINARIES[1], '--config', local_file, 'keys', 'rotate','--confirmed'], env=ENV)
	check(True, 'Local Unix socket bootstrap and root key rotation use matching peer identity')
	check(True, 'Verified remote PostgreSQL TLS, role/database creation and idempotent migrations')
	cli('owner-init', '--email', 'runtime-qa@example.invalid')
	owner = json.loads(OWNER.read_text())
	password_file = private(WORK / 'owner-password', owner['password'])
	wait_ready()
	check(server.poll() is None and request('/signin')[0] == 200, 'Service recovers automatically after configuration and database preparation')

	api('login', '--email', owner['email'], '--password-file', password_file)
	check(json.loads(api('whoami').stdout)['role'] == 'owner', 'Native CLI human login preserves owner role')
	form = private(WORK / 'server.json', json.dumps(dict(name='Runtime QA', host='vpn.example.invalid', port=443, farm='')))
	created = json.loads(api('post', '/servers', '--data-file', form).stdout)
	sid = created['id']
	check(len(json.loads(api('get', '/servers').stdout)['items']) == 1, 'CLI uses shared server creation/list API')
	for path in ['/dashboard', '/views/audit', '/views/account', '/reports?hours=24', f'/servers/{sid}/configuration', f'/servers/{sid}/routing', f'/servers/{sid}/certificates', f'/servers/{sid}/installation']:
		json.loads(api('get', path).stdout)
	check(True, 'Dashboard, audit, account, report and server detail operations return JSON')
	session = json.loads((WORK / 'session.json').read_text())
	code, _ = request('/api/manage/tenant', json.dumps({'name': 'Blocked', 'csrf': session['csrf']}).encode(), {'Content-Type': 'application/json', 'Accept': 'application/json', 'Cookie': '__Host-vhm_session=' + session['token'], 'Origin': 'https://invalid.example'})
	check(code == 403, 'Human JSON API rejects wrong Origin')
	code, _ = request('/api/manage/tenant', json.dumps({'name': 'Blocked'}).encode(), {'Content-Type': 'application/json', 'Accept': 'application/json', 'Cookie': '__Host-vhm_session=' + session['token'], 'Origin': ORIGIN})
	check(code == 403, 'Human JSON API rejects missing CSRF')
	bot_form = private(WORK / 'bot.json', json.dumps(dict(name='Runtime viewer', role='viewer', lifetime_days=1, confirmed=True)))
	bot = json.loads(api('post', '/bots', '--data-file', bot_form).stdout)
	bot_file = private(WORK / 'bot-token', bot['value'])
	api('get', '/servers', bot=bot_file)
	api('post', '/servers', '--data-file', form, bot=bot_file, expected=1)
	check(True, 'Bot CLI access respects the existing read-only role')

	bad = private(WORK / 'bad.url', app_url.replace('sslmode=verify-full', 'sslmode=disable'))
	before = CONFIG.read_bytes()
	cli('config', 'set', '--database-url-file', bad, '--public-origin', ORIGIN, expected=1)
	check(CONFIG.read_bytes() == before, 'Unverified TCP configuration is rejected without replacing settings')
	wrong = json.loads(CONFIG.read_text())
	wrong['database_url'] = app_url.replace('@localhost:', '@127.0.0.1:')
	bad_config = private(WORK / 'wrong-name.json', json.dumps(wrong))
	run([BINARIES[1], '--config', bad_config, 'database', 'check'], expected=1, env=ENV)
	check(True, 'Wrong database certificate hostname is rejected')

	original_pid = server.pid
	run(['pg_ctlcluster', '--skip-systemctl-redirect', '17', CLUSTER, 'stop'])
	wait_ready(False)
	check(server.poll() is None and server.pid == original_pid and request('/healthz')[0] == 200 and request('/signin')[0] == 200, 'Database outage does not terminate/restart HTTP service')
	run(['pg_ctlcluster', '--skip-systemctl-redirect', '17', CLUSTER, 'start'])
	wait_ready()
	api('get', '/servers')
	check(True, 'Same process and human session recover after database restart')
	from notification_fixture import NotificationFixture
	NOTIFICATION_FIXTURE=NotificationFixture(WORK,run)
	NOTIFICATION_FIXTURE.start()
	regression_env = dict(ENV, HOODMIN_QA_WORK=str(WORK), HOODMIN_QA_CONFIG=str(CONFIG), HOODMIN_QA_OWNER=str(OWNER), HOODMIN_QA_PORT=PORT, VHM_TEST_ISOLATED='1', VHM_TEST_ORIGIN=ORIGIN, VHM_TEST_CA=str(TLS / 'ca.crt'), VHM_TEST_DATABASE_URL=app_url, VHM_TEST_AGENT_ORIGIN='http://127.0.0.1:3108', PGPORT=PORT)
	result = subprocess.run(['python3', str(ROOT / 'tests/test_server_management.py')], env=regression_env, capture_output=True, text=True)
	print(result.stdout, flush=True)
	if result.returncode:
		print(result.stderr[-2000:], flush=True)
	check(result.returncode == 0, 'Server installation/certificate/removal integration')
	for script in ['test_record_removal.py','test_account_security.py']:
		result=subprocess.run(['python3',str(ROOT/'tests'/script)],env=regression_env,capture_output=True,text=True)
		print(result.stdout,flush=True)
		if result.returncode:print(result.stderr[-3000:],flush=True)
		check(result.returncode==0,'Lifecycle/security integration: '+script)
	for script in ([] if os.environ.get('HOODMIN_TEST_SKIP_REGRESSION') else ['test_operations.py']):
		result = subprocess.run(['python3', str(ROOT / 'tests' / script)], env=regression_env, capture_output=True, text=True)
		if result.returncode:
			print(result.stdout[-2500:], result.stderr[-2000:], flush=True)
		check(result.returncode == 0, 'Existing isolated regression: ' + script)
	check(app_password not in LOG.read_text() and admin_password not in LOG.read_text(), 'Server log retains diagnostics without database passwords')

	backup_admin = private(WORK / 'backup-admin.url', admin_url.replace('/postgres?', '/hoodmin?'))
	bad_backup_admin = private(WORK / 'wrong-backup-ca.url', backup_admin.read_text().replace(str(PATHS[0] / 'db-ca.crt'), str(TLS / 'ca.crt')))
	failed_backup = cli('backup', 'create', '--admin-url-file', bad_backup_admin, '--directory', WORK / 'failed-backups', expected=1)
	logs = list((WORK / 'failed-backups').glob('*/pg_dump.log'))
	check(len(logs)==1 and 'pg_dump:' in logs[0].read_text() and 'pg_dump:' in failed_backup.stderr,
		'Failed TLS backup retains the actual pg_dump error in a private log and CLI diagnostic')
	check(logs[0].stat().st_mode & 0o777 == 0o600 and not (logs[0].parent/'hoodmin-backup.json').exists()
		and (logs[0].parent/'database.dump.partial').exists(), 'Failure log is private; incomplete dump never becomes a completed backup')
	check(admin_password not in logs[0].read_text()+failed_backup.stderr and app_password not in logs[0].read_text()+failed_backup.stderr,
		'pg_dump diagnostics do not disclose application or administrator passwords')
	backup = Path(cli('backup', 'create', '--admin-url-file', backup_admin, '--directory', WORK / 'backups').stdout.strip())
	check((backup / 'database.dump').stat().st_size > 0 and (backup / 'configuration/db-ca.crt').exists() and (backup / 'master.key').read_bytes() == Path('/var/lib/hoodmin/master.key').read_bytes(), 'Remote native CLI backup includes database, config CA and exact master key')
	identity = WORK / 'recovery.agekey'
	run(['age-keygen', '-o', identity])
	identity.chmod(0o600)
	recipient = run(['age-keygen', '-y', identity]).stdout.strip()
	recipient_file = private(WORK / 'recipient.txt', recipient)
	cli('backup', 'export', '--admin-url-file', backup_admin, '--recipient-file', recipient_file, '--directory', WORK / 'backups')
	archive = WORK / 'backup.tar'
	run(['age', '--decrypt', '--identity', identity, '--output', archive, WORK / 'backups/latest.age'])
	archive.chmod(0o600)
	import tarfile
	with tarfile.open(archive) as exported:
		check(exported.extractfile('./master.key').read() == Path('/var/lib/hoodmin/master.key').read_bytes() and exported.extractfile('./database.dump').read(5) == b'PGDMP', 'Native CLI encrypted export decrypts to the exact key and valid PostgreSQL dump')
	from static_serving import exercise
	server, proxy = exercise(ROOT, WORK, ORIGIN, CONFIG, proxy, PROCESSES, server, log, CONTEXT, cli, api, request, wait_ready, run, check)
	if os.environ.get('HOODMIN_QA_BROWSER_WAIT'):
		print('BROWSER_READY '+str(WORK), flush=True)
		deadline=time.monotonic()+min(600,int(os.environ['HOODMIN_QA_BROWSER_WAIT']))
		while time.monotonic()<deadline and not (WORK/'browser-finished').exists():time.sleep(.25)
	api('logout')
	check(not (WORK / 'session.json').exists(), 'CLI logout revokes and removes its human session')
finally:
	if sys.exc_info()[0] is not None and LOG.exists():
		retained = ROOT / 'work/runtime-last-service.log'
		shutil.copy2(LOG,retained)
		retained.chmod(0o600)
	if NOTIFICATION_FIXTURE:
		NOTIFICATION_FIXTURE.close()
	for process in reversed(PROCESSES):
		if process.poll() is None:
			os.killpg(process.pid, signal.SIGTERM)
			try:
				process.wait(timeout=15)
			except subprocess.TimeoutExpired:
				os.killpg(process.pid, signal.SIGKILL)
				process.wait()
	if CREATED:
		subprocess.run(['pg_ctlcluster', '--skip-systemctl-redirect', '17', CLUSTER, 'stop'], capture_output=True)
		run(['pg_dropcluster', '17', CLUSTER])
		custom = Path('/etc/postgresql/17', CLUSTER, 'conf.d/hoodmin-qa.conf')
		custom.unlink(missing_ok=True)
		if custom.parent.exists():
			custom.parent.rmdir()
		if custom.parent.parent.exists():
			custom.parent.parent.rmdir()
	for path in [OWNER, *BINARIES]:
		path.unlink(missing_ok=True)
	for path in PATHS:
		if path.exists():
			shutil.rmtree(path)
	try:
		pwd.getpwnam('hoodmin')
	except KeyError:
		pass
	else:
		run(['userdel', 'hoodmin'])
		subprocess.run(['groupdel', 'hoodmin'], capture_output=True)
	shutil.rmtree(WORK)
print('PASS: Runtime/CLI isolated integration complete; existing services unchanged.')
