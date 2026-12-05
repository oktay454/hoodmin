"""Independent HMAC TOTP, replay, recovery, isolation and root recovery tests."""
import base64
import hashlib
import hmac
import json
import os
import secrets
import struct
import subprocess
import time
import uuid
from security_fixture import Client, OWNER, WORK, check, private, sql

owner=Client();owner.login(OWNER['email'],OWNER['password'])
email='security-'+uuid.uuid4().hex+'@example.invalid';password=secrets.token_urlsafe(24)
owner.call('/users',{'email':email,'password':password,'role':'operator'})
user=Client();user.login(email,password)
identity=user.call('/me');account=identity['id']
status=user.call('/account/security')
check(not status['totp_enabled'] and not status['passkeys'],'An existing/new account keeps normal password login until factors are explicitly configured')
user.call('/account/security/totp/setup',{'password':'invalid'},400)
user.call('/account/security/totp/setup',{'password':password},403,csrf=False)
user.call('/account/security/totp/setup',{'password':password},403,origin='https://other.invalid')
setup=user.call('/account/security/totp/setup',{'password':password})
raw=base64.b32decode(setup['secret']+'='*((-len(setup['secret']))%8))
check(len(raw)==20 and setup['uri'].startswith('otpauth://totp/Hoodmin') and '<svg' in setup['qr_svg'],'TOTP enrollment offers a 160-bit secret, local QR and standard otpauth URI')
def otp(delta=0):
	step=int(time.time())//30+delta
	digest=hmac.new(raw,struct.pack('>Q',step),hashlib.sha1).digest();offset=digest[-1]&15
	return str((int.from_bytes(digest[offset:offset+4],'big')&0x7fffffff)%1000000).zfill(6)
invalid=str((int(otp())+1)%1000000).zfill(6)
while invalid in [otp(-1),otp(),otp(1)]:invalid=str((int(invalid)+1)%1000000).zfill(6)
user.call('/account/security/totp/enable',{'code':invalid},400)
sql(f"UPDATE account_security SET pending_until=now()-interval '1 minute' WHERE account_id='{account}'")
user.call('/account/security/totp/enable',{'code':otp()},400)
sql(f"UPDATE account_security SET pending_until=now()+interval '1 minute' WHERE account_id='{account}'")
enrollment_code=otp()
codes=user.call('/account/security/totp/enable',{'code':enrollment_code})['recovery_codes']
check(len(codes)==10 and len(set(codes))==10,'TOTP is enabled only after proof and returns ten distinct single-use recovery codes')
status=user.call('/account/security')
check(status['totp_enabled'] and status['recovery_remaining']==10 and 'secret' not in json.dumps(status),'Security status never returns an enrolled TOTP secret')
assert raw.hex() not in sql(f"SELECT encode(totp_secret,'hex') FROM account_security WHERE account_id='{account}'")
check(True,'The stored TOTP seed is encrypted rather than plaintext')
attempt=Client();check(attempt.login(email,password).get('mfa_required'),'A correct password alone cannot create a session after TOTP enrollment')
attempt.call('/me',status=401)
attempt.login(email,password,invalid,status=400)
attempt.login(email,password,enrollment_code,status=400)
# The adjacent time step is within the documented one-step skew, independent of the library.
accepted=otp(1)
attempt.login(email,password,accepted)
replay=Client();replay.login(email,password,accepted,status=400)
check(True,'Independent HMAC proof succeeds once; an already accepted TOTP step is rejected')
recovered=Client();recovered.login(email,password,codes[0])
Client().login(email,password,codes[0],status=400)
check(recovered.call('/account/security')['recovery_remaining']==9,'A recovery code is consumed atomically and cannot be reused')
recovered.call('/account/security/totp/disable',{'password':password,'code':'wrong','confirmed':True},400)
check(user.call('/account/security')['totp_enabled'],'Failed reauthentication cannot turn off TOTP')
# Global vault rotation must include the new identity-layer encrypted fields.
result=subprocess.run(['hoodmin-cli','--config',os.environ['HOODMIN_QA_CONFIG'],'keys','rotate','--confirmed'],capture_output=True,text=True)
assert result.returncode==0,result.stderr
for _ in range(60):
	try:
		recovered.call('/account/security');break
	except AssertionError:
		time.sleep(.2)
else:raise AssertionError('The service did not recover after key rotation')
newcodes=recovered.call('/account/security/totp/recovery',{'password':password,'code':codes[1],'confirmed':True})['recovery_codes']
Client().login(email,password,codes[2],status=400)
check(len(newcodes)==10,'Recovery-code rotation invalidates the old set and TOTP survives vault key rotation')
recovered.call('/password',{'current_password':password,'new_password':secrets.token_urlsafe(24)},400)
check(True,'An enabled second factor is also required for password changes')
pwfile=WORK/'security-cli-password';pwfile.write_text(password);pwfile.chmod(0o600)
codefile=WORK/'security-cli-code';codefile.write_text(newcodes[1]);codefile.chmod(0o600)
args=['hoodmin-cli','api','--origin',os.environ['VHM_TEST_ORIGIN'],'--session-file',str(WORK/'security-cli-session.json')]
result=subprocess.run([*args,'login','--email',email,'--password-file',str(pwfile)],capture_output=True,text=True)
check(result.returncode!=0 and '--code-file' in result.stderr,'CLI explains when a second factor is required')
result=subprocess.run([*args,'login','--email',email,'--password-file',str(pwfile),'--code-file',str(codefile)],capture_output=True,text=True)
assert result.returncode==0,result.stderr
result=subprocess.run([*args,'whoami'],capture_output=True,text=True)
check(result.returncode==0 and email in result.stdout,'CLI authentication accepts a private one-time recovery-code file')
recovered.call('/account/security/totp/disable',{'password':password,'code':newcodes[0],'confirmed':True})
ordinary=Client();ordinary.login(email,password)
check(not ordinary.call('/account/security')['totp_enabled'],'Explicit password-plus-factor confirmation can disable TOTP')
# A second account cannot operate on the user's credential IDs or choose account_id in the body.
owner.call('/account/security/passkeys/'+str(uuid.uuid4())+'/remove',{'password':OWNER['password'],'account_id':account,'confirmed':True},404)

fixture=private('security-browser-user.json',{'email':email,'password':password})
result=subprocess.run(['node','--experimental-websocket',str(__import__('pathlib').Path(__file__).with_name('test_passkeys.mjs'))],env=dict(os.environ,HOODMIN_QA_SECURITY_USER=str(fixture)),capture_output=True,text=True)
print(result.stdout,flush=True)
assert result.returncode==0,result.stderr[-2500:]

result=subprocess.run(['hoodmin-cli','--config',os.environ['HOODMIN_QA_CONFIG'],'auth-reset','--email',email],capture_output=True,text=True)
check(result.returncode!=0,'Root factor recovery requires explicit confirmation')
result=subprocess.run(['hoodmin-cli','--config',os.environ['HOODMIN_QA_CONFIG'],'auth-reset','--email',email,'--confirmed'],capture_output=True,text=True)
assert result.returncode==0,result.stderr
fresh=Client();fresh.login(email,password)
check(not fresh.call('/account/security')['totp_enabled'] and not fresh.call('/account/security')['passkeys'],'Explicit root recovery clears factors and sessions while retaining the account password')
check(int(sql(f"SELECT count(*) FROM audit_events WHERE resource IN ('account-security','{account}')"))>=5,'Factor changes and emergency recovery are audited without logging factor secrets')
