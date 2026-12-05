"""Shared helpers for the disposable runtime fixture; no production defaults."""
import http.cookiejar
import json
import os
from pathlib import Path
import ssl
import subprocess
import urllib.error
import urllib.request

assert os.environ.get('VHM_TEST_ISOLATED') == '1'
ORIGIN = os.environ['VHM_TEST_ORIGIN']
TLS = ssl.create_default_context(cafile=os.environ['VHM_TEST_CA'])
WORK = Path(os.environ['HOODMIN_QA_WORK'])
OWNER = json.loads(Path(os.environ['HOODMIN_QA_OWNER']).read_text())

def check(ok, message):
	assert ok, message
	print('PASS:', message, flush=True)

class Client:
	def __init__(self, token=None):
		self.csrf = None
		self.token = token
		self.opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), urllib.request.HTTPSHandler(context=TLS), urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))
	def call(self, path, data=None, status=None, csrf=True, origin=ORIGIN):
		headers = {'Accept':'application/json','Origin':origin}
		if self.token:
			headers['Authorization'] = 'Bearer '+self.token
		if data is not None:
			headers['Content-Type'] = 'application/json'
			data = json.dumps({**({'csrf':self.csrf} if csrf and self.csrf else {}),**data}).encode()
		try:
			response = self.opener.open(urllib.request.Request(ORIGIN+'/api/manage'+path,data=data,headers=headers),timeout=25)
		except urllib.error.HTTPError as error:
			response = error
		with response:
			body = json.loads(response.read())
			assert (200<=response.status<300) if status is None else response.status==status, (path,response.status,body)
			return body
	def login(self, email, password, code='', status=None):
		self.csrf = self.call('/login')['csrf']
		result = self.call('/login',{'email':email,'password':password,'code':code},status=status)
		if status in (None,200) and not result.get('mfa_required'):
			self.csrf = self.call('/me')['csrf']
		return result

def sql(statement):
	result = subprocess.run(['runuser','-u','postgres','--','psql','-X','-qAt','-p',os.environ['HOODMIN_QA_PORT'],'-d','hoodmin','-v','ON_ERROR_STOP=1'],input=statement,text=True,capture_output=True)
	assert result.returncode==0,result.stderr
	return result.stdout.strip()

def private(name, value):
	path = WORK/name
	path.write_text(json.dumps(value))
	path.chmod(0o600)
	return path
