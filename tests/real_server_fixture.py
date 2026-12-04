"""Optional official ready VpnHood distribution inside the disposable runtime QA."""
import json
import os
from pathlib import Path
import pwd
import re
import shutil
import signal
import subprocess
import tempfile
import time

def exercise(client, server, sql, tenant):
	source = os.environ.get('HOODMIN_QA_VPNHOOD_DISTRIBUTION')
	if not source:
		return
	assert os.environ.get('VHM_TEST_ISOLATED') == '1'
	account = pwd.getpwnam('hoodmin')
	sid = server['id']
	with tempfile.TemporaryDirectory(prefix='hoodmin-ready-server-') as directory:
		root = Path(directory)
		os.chown(root,account.pw_uid,account.pw_gid)
		distribution = root/'distribution'
		shutil.copytree(source,distribution)
		runtime = next(distribution.rglob('*Server.runtimeconfig.json'))
		binary = runtime.with_name(runtime.name.removesuffix('.runtimeconfig.json'))
		assert binary.is_file(), 'Ready server apphost is missing'
		storage = root/'storage'
		storage.mkdir(mode=0o700)
		os.chown(storage,account.pw_uid,account.pw_gid)
		settings = storage/'appsettings.json'
		settings.write_text(json.dumps(server['settings']))
		settings.chmod(0o600)
		os.chown(settings,account.pw_uid,account.pw_gid)
		ca = root/'qa-ca.crt'
		shutil.copyfile(os.environ['VHM_TEST_CA'],ca)
		ca.chmod(0o644)
		env = {'PATH':'/usr/bin:/bin','HOME':str(root),'LANG':'C.UTF-8',
			'SSL_CERT_FILE':str(ca),'DOTNET_CLI_TELEMETRY_OPTOUT':'1','DOTNET_NOLOGO':'1'}
		sql(f"UPDATE servers SET status=NULL,info=NULL,last_seen=NULL WHERE tenant_id='{tenant}' AND id='{sid}';")
		def unprivileged():
			os.setgid(account.pw_gid)
			os.setuid(account.pw_uid)
		log = (root/'stdout.log').open('wb')
		process = subprocess.Popen([str(binary)],cwd=root,env=env,stdout=log,stderr=log,
			start_new_session=True,preexec_fn=unprivileged)
		try:
			applied = False
			for _ in range(100):
				data = client.call(f'/servers/{sid}/configuration')
				status = data.get('status') or {}
				if status.get('configCode') == data['base_code'] and not status.get('configError'):
					applied = True
					break
				if process.poll() is not None:
					break
				time.sleep(.5)
			if not applied:
				for file in [root/'stdout.log',storage/'logs/server.log']:
					if not file.exists():continue
					for line in file.read_text(errors='replace').splitlines()[-55:]:
						if re.search(r'authorization|secret|password|bearer|rawData',line,re.I):continue
						print(re.sub(r'[A-Za-z0-9+/=_-]{90,}','[omitted]',line),flush=True)
			assert applied, 'Official ready server did not acknowledge the Hoodmin configuration'
			assert sql(f"SELECT info IS NOT NULL AND last_seen IS NOT NULL FROM servers WHERE tenant_id='{tenant}' AND id='{sid}'") == 't'
			print('PASS: official VpnHood 9.1.878 ready server configures and reports status through /api/tower',flush=True)
		finally:
			if process.poll() is None:
				os.killpg(process.pid,signal.SIGTERM)
				try:process.wait(timeout=15)
				except subprocess.TimeoutExpired:
					os.killpg(process.pid,signal.SIGKILL)
					process.wait()
			log.close()
