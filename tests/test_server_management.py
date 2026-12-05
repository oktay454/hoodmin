#!/usr/bin/python3
"""Runs only inside test_runtime_cli.py's disposable PostgreSQL/TLS fixture."""
import http.cookiejar
import json
import os
from pathlib import Path
import secrets
import socket
import ssl
import subprocess
import urllib.error
import urllib.request
import uuid

assert os.environ.get('VHM_TEST_ISOLATED') == '1'
ORIGIN = os.environ['VHM_TEST_ORIGIN']
CONTEXT = ssl.create_default_context(cafile=os.environ['VHM_TEST_CA'])
OWNER = json.loads(Path(os.environ['HOODMIN_QA_OWNER']).read_text())
WORK = Path(os.environ['HOODMIN_QA_WORK'])

def check(value, message):
	assert value, message
	print('PASS:', message, flush=True)

class Client:
	def __init__(self, token=None):
		self.token = token
		self.csrf = None
		self.opener = urllib.request.build_opener(urllib.request.ProxyHandler({}),
			urllib.request.HTTPSHandler(context=CONTEXT),
			urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))
	def call(self, path, data=None, status=None, csrf=True):
		headers = {'Accept':'application/json', 'Origin':ORIGIN}
		if self.token:
			headers['Authorization'] = 'Bearer ' + self.token
		if data is not None:
			headers['Content-Type'] = 'application/json'
			data = json.dumps({**({'csrf':self.csrf} if csrf and self.csrf is not None else {}), **data}).encode()
		try:
			response = self.opener.open(urllib.request.Request(ORIGIN+'/api/manage'+path, data=data, headers=headers), timeout=8)
		except urllib.error.HTTPError as error:
			response = error
		with response:
			check(200 <= response.status < 300 if status is None else response.status == status,
				'HTTP '+str(response.status)+' for '+path)
			return json.loads(response.read())
	def login(self, email, password):
		self.csrf = self.call('/login')['csrf']
		self.call('/login', {'email':email,'password':password})
		self.csrf = self.call('/me')['csrf']

def sql(statement):
	result = subprocess.run(['runuser','-u','postgres','--','psql','-X','-qAt',
		'-p',os.environ['HOODMIN_QA_PORT'],'-d','hoodmin','-v','ON_ERROR_STOP=1'],
		input=statement,text=True,capture_output=True)
	assert result.returncode == 0, result.stderr
	return result.stdout.strip()

owner = Client()
owner.login(OWNER['email'], OWNER['password'])
identity = owner.call('/me')
tenant, actor = identity['tenant'], identity['id']
owner.call('/farms', {'name':'Removal QA group'})
farm = next(row['id'] for row in owner.call('/farms')['items'] if row['name']=='Removal QA group')
with socket.socket() as listener:
	listener.bind(('0.0.0.0',0))
	vpn_port = listener.getsockname()[1]
a = owner.call('/servers', {'name':'Removal QA','host':'remove.example.invalid','port':vpn_port,'farm':farm})
b = owner.call('/servers', {'name':'Keep QA','host':'keep.example.invalid','port':443,'farm':farm})
sid, keep = a['id'], b['id']
manual = owner.call(f'/servers/{sid}/installation')
check(manual['settings']['HttpAccessManager']['Authorization'] == a['settings']['HttpAccessManager']['Authorization'],
	'Reopening installation preserves the existing agent credentials')
check(manual['commands'][0].startswith('bash <(wget -qO- ') and 'VpnHoodServer-linux.sh' in manual['commands'][0],
	'Installation API exposes the standalone official Linux installer command')
for prefix in ['agent','tower']:
	def protocol_call(path, data=None, authenticated=True):
		headers = {'Content-Type':'application/json'}
		if authenticated:
			headers['Authorization'] = a['settings']['HttpAccessManager']['Authorization']
		request = urllib.request.Request(ORIGIN+'/api/'+prefix+'/'+path,
			data=None if data is None else json.dumps(data).encode(),headers=headers)
		try:
			response = urllib.request.urlopen(request,context=CONTEXT,timeout=8)
		except urllib.error.HTTPError as error:
			response = error
		with response:
			return response.status,json.loads(response.read())
	status, configuration = protocol_call('configure', {'serverVersion':'QA'})
	check(status==200 and bool(configuration.get('configCode')), prefix+' configure returns a usable VPN configuration')
	status, response = protocol_call('status', {'configCode':configuration['configCode'],'sessionUsages':[]})
	check(status==200 and response['configCode']==configuration['configCode'], prefix+' status acknowledges the same configuration')
	check(protocol_call('sessions')[0]==200, prefix+' lists only authenticated server sessions')
	check(protocol_call('configure', {}, authenticated=False)[0]==401, prefix+' rejects missing agent credentials')
	check(protocol_call('acme/http01_key_authorization?token=0123456789abcdef')[0]==404,
		prefix+' HTTP-01 route handles a missing challenge')
certificates = owner.call(f'/servers/{sid}/certificates')['certificates']
from datetime import datetime
check(datetime.fromisoformat(certificates[0][1]).utcoffset().total_seconds() == 0,
	'Certificate expiry API uses an unambiguous UTC timestamp')
from real_server_fixture import exercise
exercise(owner,a,sql,tenant)

for role in ['viewer','operator']:
	bot = owner.call('/bots', {'name':'Removal '+role,'role':role,'lifetime_days':1,'confirmed':True})
	client = Client(json.loads(bot['value'])['authorization'].removeprefix('Bearer '))
	client.call(f'/servers/{sid}/remove', status=403)
	client.call(f'/servers/{sid}/remove', {'name':'Removal QA','confirmed':True}, status=403)
	if role == 'viewer':
		client.call(f'/servers/{sid}/installation', status=403)
check(True, 'Viewer/operator roles cannot delete servers; viewers cannot read installation credentials')

password = secrets.token_urlsafe(24)
password_file = WORK/'removal-other-password'
password_file.write_text(password)
password_file.chmod(0o600)
other_tenant = str(uuid.uuid4())
email = 'removal-'+uuid.uuid4().hex+'@example.invalid'
result = subprocess.run(['hoodmin-cli','--config',os.environ['HOODMIN_QA_CONFIG'],
	'create-account','--tenant',other_tenant,'--tenant-name','Other removal QA',
	'--email',email,'--password-file',str(password_file),'--role','admin'],capture_output=True,text=True)
assert result.returncode == 0, result.stderr
other = Client()
other.login(email,password)
other.call(f'/servers/{sid}/remove', status=404)
other.call(f'/servers/{sid}/remove', {'name':'Removal QA','confirmed':True}, status=404)
other.call(f'/servers/{sid}/installation', status=404)
check(True, 'Another tenant cannot read or delete the target server')

token = owner.call('/tokens', {'server':sid,'name':'Removal token','count':1,'max_clients':2,'max_gib':0,'expires':''})['keys'][0]['id']
keep_token = owner.call('/tokens', {'server':keep,'name':'Keep token','count':1,'max_clients':2,'max_gib':0,'expires':''})['keys'][0]['id']
sql(f"""
INSERT INTO sessions(tenant_id,server_id,token_id,client_hash,session_key,protocol_version)
VALUES ('{tenant}','{sid}','{token}',decode('01','hex'),decode('01','hex'),10),
('{tenant}','{keep}','{token}',decode('02','hex'),decode('02','hex'),10),
('{tenant}','{keep}','{keep_token}',decode('03','hex'),decode('03','hex'),10);
INSERT INTO ad_rewards(tenant_id,session_id,ad_hash)
SELECT tenant_id,id,decode(repeat('ab',32),'hex') FROM sessions WHERE tenant_id='{tenant}' AND server_id='{sid}';
INSERT INTO access_devices(tenant_id,token_id,client_hash) VALUES ('{tenant}','{token}',decode('01','hex'));
INSERT INTO access_codes(tenant_id,token_id,code_hash) VALUES ('{tenant}','{token}',decode(repeat('cd',32),'hex'));
INSERT INTO acme_challenges VALUES ('{tenant}','{sid}','0123456789abcdef','0123456789abcdef',now()+interval '1 hour');
INSERT INTO server_samples VALUES ('{tenant}','{sid}',now(),'{{}}');
INSERT INTO notification_states VALUES ('{tenant}','server/{sid}','offline') ON CONFLICT(tenant_id,resource) DO UPDATE SET state='offline';
"""
)
owner.call(f'/servers/{sid}/remove', {'name':'Removal QA','confirmed':True}, status=403, csrf=False)
owner.call(f'/servers/{sid}/remove', {'name':'Removal QA'}, status=400)
owner.call(f'/servers/{sid}/remove', {'name':'Wrong','confirmed':True}, status=400)
job = str(uuid.uuid4())
sql(f"INSERT INTO install_jobs(tenant_id,id,server_id,actor_id,host,ssh_port,ssh_user) VALUES ('{tenant}','{job}','{sid}','{actor}','qa.invalid',22,'root');")
owner.call(f'/servers/{sid}/remove', {'name':'Removal QA','confirmed':True}, status=409)
sql(f"UPDATE install_jobs SET status='Succeeded' WHERE id='{job}';")
order = str(uuid.uuid4())
sql(f"INSERT INTO acme_orders(tenant_id,id,server_id,domain,email,enabled,status,lease_until) VALUES ('{tenant}','{order}','{sid}','qa.invalid','qa@example.invalid',false,'Running',now()+interval '1 hour');")
owner.call(f'/servers/{sid}/remove', {'name':'Removal QA','confirmed':True}, status=409)
sql(f"UPDATE acme_orders SET status='Succeeded',lease_until=NULL WHERE id='{order}';")
publication = str(uuid.uuid4())
sql(f"INSERT INTO external_publications(tenant_id,id,farm_id,seed_id,name,publish_url,specification,enabled) VALUES ('{tenant}','{publication}','{farm}','{sid}','Blocked removal','https://example.invalid/qa',decode('01','hex'),false);")
owner.call(f'/servers/{sid}/remove', {'name':'Removal QA','confirmed':True}, status=409)
check(sql(f"SELECT count(*) FROM access_tokens WHERE tenant_id='{tenant}' AND id='{token}'") == '1',
	'Rejected deletion leaves dependent VPN records intact')
sql(f"DELETE FROM external_publications WHERE id='{publication}';")
owner.call(f'/servers/{sid}/remove', {'name':'Removal QA','confirmed':True})
owner.call(f'/servers/{sid}/remove', status=404)
for table,column in [('servers','id'),('access_tokens','server_id'),('sessions','server_id'),
	('acme_orders','server_id'),('acme_challenges','server_id'),('server_samples','server_id'),('install_jobs','server_id')]:
	check(sql(f"SELECT count(*) FROM {table} WHERE tenant_id='{tenant}' AND {column}='{sid}'") == '0',
		'Removal cleans '+table)
check(sql(f"SELECT count(*) FROM sessions WHERE tenant_id='{tenant}' AND token_id='{token}'") == '0',
	'Removal also cleans sessions on another group member using the removed token')
check(sql(f"SELECT count(*) FROM sessions WHERE tenant_id='{tenant}' AND token_id='{keep_token}'") == '1',
	'Unrelated server and access-key sessions survive deletion')
check(sql(f"SELECT count(*) FROM audit_events WHERE tenant_id='{tenant}' AND action='Sunucu silindi'") == '1',
	'Server removal preserves a permanent audit event')
check(any(server['id'] == keep for server in owner.call('/servers')['items']), 'Other VPN servers remain manageable')
request = urllib.request.Request(ORIGIN+'/api/agent/configure',data=b'{}',headers={
	'Authorization':a['settings']['HttpAccessManager']['Authorization'],'Content-Type':'application/json'})
try:
	response = urllib.request.urlopen(request,context=CONTEXT,timeout=5)
except urllib.error.HTTPError as error:
	response = error
with response:
	check(response.status == 401, 'Deleted server agent credentials no longer authenticate')
# The intentionally malformed key above belongs only to this FK-cleanup test.
# Remove it after proving unrelated rows survived, before later vault-rotation tests.
sql(f"DELETE FROM sessions WHERE tenant_id='{tenant}' AND token_id='{keep_token}';")
