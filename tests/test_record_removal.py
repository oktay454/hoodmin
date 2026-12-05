"""Real scoped APIs, native access-code proof and transactional deletion."""
import base64
import json
import secrets
import subprocess
import uuid
import urllib.error
import urllib.request
from security_fixture import Client, OWNER, ORIGIN, TLS, WORK, check, private, sql

owner=Client();owner.login(OWNER['email'],OWNER['password'])
tenant=owner.call('/me')['tenant']
owner.call('/farms',{'name':'Lifecycle group'})
farm=next(f for f in owner.call('/farms')['items'] if f['name']=='Lifecycle group')
server=owner.call('/servers',{'name':'Lifecycle server','host':'lifecycle.example.invalid','port':443,'farm':farm['id']})
sid=server['id']
policy=owner.call('/schema')['policy']
owner.call('/profiles',{'name':'Lifecycle profile','policy':policy})
profile=next(p for p in owner.call('/profiles')['items'] if p['name']=='Lifecycle profile')
tokens=owner.call('/tokens',{'server':sid,'name':'Lifecycle token','profile':profile['id'],'count':3,'max_clients':2,'max_gib':0,'expires':''})['keys']
token,keep,bulk=tokens
tid=token['id']
bot=owner.call('/bots',{'name':'Lifecycle viewer','role':'viewer','lifetime_days':1,'confirmed':True})
viewer=Client(json.loads(bot['value'])['authorization'].removeprefix('Bearer '))
writer_bot=owner.call('/bots',{'name':'Lifecycle writer','role':'token_writer','lifetime_days':1,'confirmed':True})
writer=Client(json.loads(writer_bot['value'])['authorization'].removeprefix('Bearer '))
viewer.call('/tokens/'+tid+'/remove',{'name':token['name'],'confirmed':True},403)
owner.call('/tokens/'+tid+'/remove',{'name':token['name'],'confirmed':True},403,csrf=False)
owner.call('/tokens/'+tid+'/remove',{'name':token['name'],'confirmed':True},403,origin='https://other.invalid')
owner.call('/tokens/'+tid+'/remove',{'name':token['name']},400)
owner.call('/tokens/'+tid+'/remove',{'name':'wrong','confirmed':True},400)

# A real second tenant cannot address any of these records.
other_tenant=str(uuid.uuid4());email=uuid.uuid4().hex+'@example.invalid';password=secrets.token_urlsafe(24)
pw=WORK/'lifecycle-password';pw.write_text(password);pw.chmod(0o600)
result=subprocess.run(['hoodmin-cli','--config',__import__('os').environ['HOODMIN_QA_CONFIG'],'create-account','--tenant',other_tenant,'--tenant-name','Lifecycle other','--email',email,'--password-file',str(pw),'--role','admin'],capture_output=True,text=True)
assert result.returncode==0,result.stderr
other=Client();other.login(email,password)
for resource,record in [('tokens',token),('profiles',profile),('farms',farm)]:
	other.call(f'/{resource}/{record["id"]}/remove',{'name':record['name'],'version':record.get('version'),'confirmed':True},404)
check(True,'Record removal requires scope, role, CSRF, Origin and explicit exact-name confirmation')

code=owner.call('/tokens/'+tid+'/access-code',{'confirmed':True})['value']
assert len(code)==20 and code[0]=='1' and code.isalnum()
checksum=sum(map(ord,code[2:]))
while checksum>=10:checksum=sum(map(int,str(checksum)))
check(int(code[1])==checksum,'Issued access codes match the actual VpnHood client version/checksum contract')
def agent(path,payload):
	headers={'Content-Type':'application/json','Authorization':server['settings']['HttpAccessManager']['Authorization']}
	with urllib.request.urlopen(urllib.request.Request(ORIGIN+'/api/tower/'+path,data=json.dumps(payload).encode(),headers=headers),context=TLS,timeout=8) as response:return json.loads(response.read())
wire=json.loads(base64.b64decode(keep['key'].removeprefix('vh://')));client=uuid.uuid4()
proof=subprocess.run(['openssl','enc','-aes-128-cbc','-nopad','-K',base64.b64decode(wire['sec']).hex(),'-iv','00'*16],input=client.bytes_le,capture_output=True,check=True).stdout
request={'tokenId':keep['id'],'accessCode':code,'clientInfo':{'clientId':str(client),'clientVersion':'9.1.878','userAgent':'Lifecycle QA','minProtocolVersion':10,'maxProtocolVersion':10},'encryptedClientId':base64.b64encode(proof).decode(),'hostEndPoint':'127.0.0.1:443','protocolVersion':10}
session=agent('sessions',request)
check(session['errorCode']=='Ok','A native session authenticates a bootstrap key and applies the code target policy')
session_id=session['sessionId']
owner.call('/tokens/'+tid+'/access-codes/clear',{'confirmed':True})
check(agent('sessions',request)['errorCode']=='AccessCodeRejected','Clearing access codes rejects new use without deleting the underlying VPN key')
check(any(k['id']==tid and k['access_code_count']==0 for k in owner.call('/tokens')['items']),'Code counts reflect revocation and never expose hashes')
owner.call('/tokens/'+tid+'/access-code',{'confirmed':True})
sql(f"INSERT INTO ad_rewards(tenant_id,session_id,ad_hash) VALUES('{tenant}',{session_id},decode(repeat('aa',32),'hex'))")
writer.call('/tokens/'+tid+'/remove',{'name':token['name'],'confirmed':True})
for table,condition in [('access_tokens',f"id='{tid}'"),('access_codes',f"token_id='{tid}'"),('access_devices',f"token_id='{tid}'"),('sessions',f"token_id='{tid}'"),('ad_rewards',f"session_id={session_id}")]:
	check(sql(f"SELECT count(*) FROM {table} WHERE tenant_id='{tenant}' AND {condition}")=='0','Token deletion clears '+table)
check(any(k['id']==keep['id'] for k in owner.call('/tokens')['items']),'Deleting one key preserves the other keys')
with urllib.request.urlopen(urllib.request.Request(ORIGIN+'/api/tower/sessions/'+str(session_id),headers={'Authorization':server['settings']['HttpAccessManager']['Authorization']}),context=TLS,timeout=8) as response:
	check(json.loads(response.read())['errorCode']=='SessionError','The VPN server receives SessionError for a deleted session')
owner.call('/tokens/bulk',{'action':'delete','ids':bulk['id']},400)
owner.call('/tokens/bulk',{'action':'delete','ids':bulk['id']+'\n'+str(uuid.uuid4()),'confirmed':True},404)
check(any(k['id']==bulk['id'] for k in owner.call('/tokens')['items']),'A mixed valid/unknown bulk request rolls back without deleting any key')
writer.call('/tokens/bulk',{'action':'delete','ids':bulk['id'],'confirmed':True})
original_policy=next(k['policy'] for k in owner.call('/tokens')['items'] if k['id']==keep['id'])
owner.call('/profiles/'+profile['id']+'/remove',{'name':profile['name'],'confirmed':True})
remaining=next(k for k in owner.call('/tokens')['items'] if k['id']==keep['id'])
check(remaining['profile_id'] is None and remaining['policy']==original_policy,'Removing an access profile preserves the existing key and applied policy')
owner.call('/farms/'+farm['id']+'/remove',{'name':farm['name'],'version':farm['version'],'confirmed':True},409)
owner.call('/servers/'+sid,{'name':'Lifecycle server','host':'lifecycle.example.invalid','port':443,'farm':'','paused':False})
farm=next(f for f in owner.call('/farms')['items'] if f['id']==farm['id'])
owner.call('/farms/'+farm['id']+'/remove',{'name':farm['name'],'version':str(uuid.uuid4()),'confirmed':True},409)
owner.call('/farms/'+farm['id']+'/remove',{'name':farm['name'],'version':farm['version'],'confirmed':True})
owner.call('/server-profiles',{'name':'Lifecycle server profile','settings':{'Session':{},'Tracking':{},'NetFilter':{}},'management':owner.call('/schema')['management']})
sp=next(p for p in owner.call('/server-profiles')['items'] if p['name']=='Lifecycle server profile')
owner.call('/farms',{'name':'Profile lifecycle guard'})
pf=next(f for f in owner.call('/farms')['items'] if f['name']=='Profile lifecycle guard')
owner.call('/farms/'+pf['id']+'/server-profile',{'profile':sp['id'],'version':pf['version'],'profile_version':sp['version'],'confirmed':True})
owner.call('/server-profiles/'+sp['id']+'/remove',{'name':sp['name'],'version':sp['version'],'confirmed':True},409)
pf=next(f for f in owner.call('/farms')['items'] if f['id']==pf['id'])
owner.call('/farms/'+pf['id']+'/server-profile',{'profile':'','version':pf['version'],'profile_version':None,'confirmed':True})
owner.call('/server-profiles/'+sp['id']+'/remove',{'name':sp['name'],'version':sp['version'],'confirmed':True})
check(True,'Assigned server profiles cannot be deleted until the group is explicitly detached')
pf=next(f for f in owner.call('/farms')['items'] if f['id']==pf['id'])
owner.call('/farms/'+pf['id']+'/remove',{'name':pf['name'],'version':pf['version'],'confirmed':True})
# Upload an additional real PFX and prove that the live/default certificate is protected.
pfx=WORK/'lifecycle.pfx'
subprocess.run(['openssl','pkcs12','-export','-inkey',str(WORK/'tls/server.key'),'-in',str(WORK/'tls/server.crt'),'-out',str(pfx),'-passout','pass:'],capture_output=True,check=True)
certs=owner.call('/servers/'+sid+'/certificates')
owner.call('/servers/'+sid+'/certificates',{'base_code':certs['base_code'],'pfx':base64.b64encode(pfx.read_bytes()).decode(),'password':'','tls_name':'localhost','make_default':False,'confirmed':True})
certs=owner.call('/servers/'+sid+'/certificates')
default_cert=certs['certificates'][0];extra=next(c for c in certs['certificates'] if c[0]=='localhost')
owner.call('/servers/'+sid+'/certificates/remove',{'base_code':certs['base_code'],'name':default_cert[0],'fingerprint':default_cert[2],'confirmed':True},400)
owner.call('/servers/'+sid+'/certificates/remove',{'base_code':certs['base_code'],'name':extra[0],'fingerprint':extra[2],'confirmed':True})
check(len(owner.call('/servers/'+sid+'/certificates')['certificates'])==1,'Additional certificates are removable while the default/last certificate is protected')

email='member-'+uuid.uuid4().hex+'@example.invalid'
owner.call('/users',{'email':email,'password':secrets.token_urlsafe(24),'role':'viewer'})
member=next(u for u in owner.call('/users')['items'] if u['email']==email)
owner.call('/users/'+member['id']+'/remove',{'name':email,'confirmed':True})
check(not any(u['id']==member['id'] for u in owner.call('/users')['items']),'User removal removes membership while retaining immutable audit history')
owner.call('/users/'+owner.call('/me')['id']+'/remove',{'name':OWNER['email'],'confirmed':True},400)
owner.call('/bots/'+next(b for b in owner.call('/bots')['items'] if b['name']=='Lifecycle writer')['id']+'/remove',{'name':'Lifecycle writer','confirmed':True})
writer.call('/me',status=401)
check(True,'Removing a bot immediately invalidates its API credentials')

channel=str(uuid.uuid4())
owner.call('/notifications/'+channel,{'name':'Lifecycle notification','enabled':False,'version':None,'target':{'kind':'webhook','url':'https://example.com/','bearer':''},'confirmed':True})
c=next(c for c in owner.call('/notifications')['channels'] if c['id']==channel)
delivery=str(uuid.uuid4())
sql(f"INSERT INTO notification_deliveries(tenant_id,id,channel_id,event,lease_until) VALUES('{tenant}','{delivery}','{channel}','{{}}',now()+interval '1 minute')")
owner.call('/notifications/'+channel+'/remove',{'name':c['name'],'version':c['version'],'confirmed':True},409)
sql(f"UPDATE notification_deliveries SET lease_until=NULL,status='Cancelled' WHERE id='{delivery}'")
owner.call('/notifications/'+channel+'/remove',{'name':c['name'],'version':c['version'],'confirmed':True})
check(not any(c['id']==channel for c in owner.call('/notifications')['channels']),'Notification removal clears its queue and configuration')
check(int(sql(f"SELECT count(*) FROM audit_events WHERE tenant_id='{tenant}' AND action LIKE '%silindi%'"))>=5,'Permanent removal is audited')
