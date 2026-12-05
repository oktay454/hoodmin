/* Actual isolated HTTPS API + Chromium's CTAP2 authenticator; no mocked signatures. */
import assert from 'node:assert/strict';
import {readFile,mkdir,mkdtemp,rm,writeFile} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {spawn,execFileSync} from 'node:child_process';
import {createHmac} from 'node:crypto';
assert.equal(process.env.VHM_TEST_ISOLATED,'1');
const origin=process.env.VHM_TEST_ORIGIN,work=process.env.HOODMIN_QA_WORK;
const identity=JSON.parse(await readFile(process.env.HOODMIN_QA_SECURITY_USER,'utf8'));
const profile=await mkdtemp(tmpdir()+'/hoodmin-passkeys-');
const publicKey=execFileSync('openssl',['x509','-in',work+'/tls/server.crt','-pubkey','-noout']);
const der=execFileSync('openssl',['pkey','-pubin','-outform','DER'],{input:publicKey});
const fingerprint=execFileSync('openssl',['dgst','-sha256','-binary'],{input:der}).toString('base64');
let browser,ws,seq=0,loginCsrf;const pending=new Map(),errors=[];
function c(method,params={}) {const id=++seq;return new Promise((resolve,reject)=>{const timer=setTimeout(()=>{pending.delete(id);reject(Error('CDP timeout: '+method));},20000);pending.set(id,{resolve:x=>{clearTimeout(timer);resolve(x)},reject:x=>{clearTimeout(timer);reject(x)}});ws.send(JSON.stringify({id,method,params}));});}
async function evaluate(expression) {const result=await c('Runtime.evaluate',{expression,awaitPromise:true,returnByValue:true,userGesture:true});assert(!result.exceptionDetails,result.exceptionDetails?.exception?.description);return result.result.value;}
async function wait(expression) {for(let i=0;i<120;i++){if(await evaluate(expression))return;await new Promise(r=>setTimeout(r,100));}throw Error('Browser condition timed out: '+expression);}
async function navigate(path) {await c('Page.navigate',{url:origin+path});await wait('document.querySelector("main") && document.querySelector("#app").getAttribute("aria-busy")!=="true"');}
async function click(label) {await evaluate(`Array.from(document.querySelectorAll('button')).find(b=>b.textContent===${JSON.stringify(label)}).click()`);}
async function api(path,data,expected=200,login=false) {
	if(login && (path.endsWith('/start') || !loginCsrf))loginCsrf=await evaluate("fetch('/api/manage/login').then(r=>r.json()).then(d=>d.csrf)");
	const output=await evaluate(`(async()=>{const nonce=${login?'({csrf:'+JSON.stringify(loginCsrf)+'})':"await(await fetch('/api/manage/me')).json()"};const response=await fetch('/api/manage'+${JSON.stringify(path)},{method:${data===undefined?'"GET"':'"POST"'},headers:{'Content-Type':'application/json'},${data===undefined?'':`body:JSON.stringify({...${JSON.stringify(data)},csrf:nonce.csrf}),`}cache:'no-store'});return {status:response.status,body:await response.json()};})()`);
	assert(expected===200 ? output.status>=200 && output.status<300 : output.status===expected,path+' '+JSON.stringify(output));return output.body;
}
async function credential(start,registration=false) {
	return evaluate(`(async()=>{
		const dec=s=>Uint8Array.from(atob(s.replace(/-/g,'+').replace(/_/g,'/')),c=>c.charCodeAt(0));
		const enc=b=>btoa(String.fromCharCode(...new Uint8Array(b))).replace(/\\+/g,'-').replace(/\\//g,'_').replace(/=+$/,'');
		const options=${JSON.stringify(start.options)};options.publicKey.challenge=dec(options.publicKey.challenge);
		if(${registration}){options.publicKey.user.id=dec(options.publicKey.user.id);options.publicKey.excludeCredentials=options.publicKey.excludeCredentials?.map(c=>({...c,id:dec(c.id)}));}
		else options.publicKey.allowCredentials=options.publicKey.allowCredentials?.map(c=>({...c,id:dec(c.id)}));
		const cred=await navigator.credentials.${registration?'create':'get'}(options),response={clientDataJSON:enc(cred.response.clientDataJSON)};
		if(${registration}){response.attestationObject=enc(cred.response.attestationObject);response.transports=cred.response.getTransports();}
		else {response.authenticatorData=enc(cred.response.authenticatorData);response.signature=enc(cred.response.signature);response.userHandle=cred.response.userHandle?enc(cred.response.userHandle):null;}
		return {challenge_id:${JSON.stringify(start.challenge_id)},credential:{id:cred.id,rawId:enc(cred.rawId),type:cred.type,response,clientExtensionResults:cred.getClientExtensionResults()}};
	})()`);
}
function otp(secret) {
	const alphabet='ABCDEFGHIJKLMNOPQRSTUVWXYZ234567';let bits='';for(const ch of secret)bits+=alphabet.indexOf(ch).toString(2).padStart(5,'0');
	const raw=Buffer.from(bits.match(/.{8}/g).map(v=>parseInt(v,2))),counter=Buffer.alloc(8);counter.writeBigUInt64BE(BigInt(Math.floor(Date.now()/30000)));
	const digest=createHmac('sha1',raw).update(counter).digest(),offset=digest.at(-1)&15;
	return String((digest.readUInt32BE(offset)&0x7fffffff)%1000000).padStart(6,'0');
}
try {
	browser=spawn('chromium',['--headless','--no-sandbox','--disable-dev-shm-usage','--disable-gpu','--no-first-run','--ignore-certificate-errors-spki-list='+fingerprint,'--remote-debugging-port=0','--user-data-dir='+profile,'about:blank'],{stdio:'ignore'});
	let port;for(let i=0;i<100;i++){try{port=Number((await readFile(profile+'/DevToolsActivePort','utf8')).split('\n')[0]);break}catch{await new Promise(r=>setTimeout(r,100))}}
	assert(port,'Chromium started');const tabs=await(await fetch('http://127.0.0.1:'+port+'/json')).json();ws=new WebSocket(tabs.find(t=>t.type==='page').webSocketDebuggerUrl);await new Promise(r=>ws.addEventListener('open',r,{once:true}));
	ws.addEventListener('message',event=>{const message=JSON.parse(event.data);if(message.id){const p=pending.get(message.id);pending.delete(message.id);if(p)message.error?p.reject(Error(message.error.message)):p.resolve(message.result);}else if(message.method==='Runtime.exceptionThrown')errors.push(message.params.exceptionDetails.text);});
	await c('Runtime.enable');await c('Page.enable');await c('WebAuthn.enable');
	await c('WebAuthn.addVirtualAuthenticator',{options:{protocol:'ctap2',transport:'internal',hasResidentKey:true,hasUserVerification:true,isUserVerified:true,automaticPresenceSimulation:true}});
	await navigate('/signin');await wait('!!document.querySelector("input[name=email]")');
	await evaluate(`localStorage.setItem('hoodmin.language','tr');document.querySelector('input[name=email]').value=${JSON.stringify(identity.email)};document.querySelector('input[name=password]').value=${JSON.stringify(identity.password)};document.querySelector('form').requestSubmit()`);
	await wait('location.pathname==="/" && !!document.querySelector(".account-link")');
	await navigate('/account');await wait('Array.from(document.querySelectorAll("h2")).some(h=>h.textContent.includes("Geçiş anahtarları"))');
	await click('Geçiş anahtarı ekle');await wait('!!document.querySelector("dialog input[name=name]")');
	await evaluate(`document.querySelector('dialog input[name=name]').value='QA platform key';document.querySelector('dialog input[name=password]').value=${JSON.stringify(identity.password)};document.querySelector('dialog form').requestSubmit()`);
	await wait('!document.querySelector("dialog") && document.querySelector("main").textContent.includes("QA platform key")');
	let settings=await api('/account/security');assert.equal(settings.passkeys.length,1);
	console.log('PASS: Real account UI registers a user-verified CTAP2 passkey and shows its label');
	await mkdir('work/account-security-ui',{recursive:true});await c('Page.captureScreenshot',{format:'png'}).then(r=>writeFile('work/account-security-ui/passkeys.png',Buffer.from(r.data,'base64')));
	const invalidStart=await api('/account/security/passkeys/start',{password:identity.password,name:'Rejected origin'});
	// The exclusion hint normally prevents enrolling the same device twice.
	// Remove that client hint only to obtain a fresh assertion for the origin-tampering test.
	invalidStart.options.publicKey.excludeCredentials=[];
	const invalid=await credential(invalidStart,true),original=structuredClone(invalid);
	const clientData=JSON.parse(Buffer.from(invalid.credential.response.clientDataJSON,'base64url').toString());clientData.origin='https://other.invalid';invalid.credential.response.clientDataJSON=Buffer.from(JSON.stringify(clientData)).toString('base64url');
	await api('/account/security/passkeys/finish',invalid,400);await api('/account/security/passkeys/finish',original,400);
	assert.equal((await api('/account/security')).passkeys.length,1);
	console.log('PASS: Invalid origin/signature is rejected and the failed registration challenge cannot be replayed');
	const expiring=await api('/login/passkey/start',{email:identity.email},200,true),expiredAssertion=await credential(expiring);
	execFileSync('runuser',['-u','postgres','--','psql','-X','-q','-p',process.env.HOODMIN_QA_PORT,'-d','hoodmin','-v','ON_ERROR_STOP=1','-c',`UPDATE auth_challenges SET expires_at=now()-interval '1 second' WHERE id='${expiring.challenge_id}'`]);
	await api('/login/passkey/finish',expiredAssertion,400,true);
	console.log('PASS: An otherwise valid authenticator assertion is rejected after challenge expiry');
	const login=await api('/login/passkey/start',{email:identity.email},200,true);
	assert.equal(login.options.publicKey.userVerification,'required');
	const assertion=await credential(login);await api('/login/passkey/finish',assertion,200,true);await api('/login/passkey/finish',assertion,400,true);
	console.log('PASS: Native passkey assertion opens a session once; replay is rejected and user verification is required');
	const setup=await api('/account/security/totp/setup',{password:identity.password});
	const recovery=(await api('/account/security/totp/enable',{code:otp(setup.secret)})).recovery_codes;
	await api('/logout',{});await navigate('/signin');await wait('!!document.querySelector("input[name=email]")');
	await evaluate(`document.querySelector('input[name=email]').value=${JSON.stringify(identity.email)};document.querySelector('input[name=password]').value=${JSON.stringify(identity.password)};document.querySelector('form').requestSubmit()`);
	await wait('document.querySelector("input[name=code]")?.closest("label").hidden===false');
	assert.equal(await evaluate('location.pathname'),'/signin');
	await click('Geçiş anahtarıyla giriş');await wait('location.pathname==="/" && !!document.querySelector(".account-link")');
	assert.equal((await api('/account/security')).totp_enabled,true);
	console.log('PASS: Password-only UI asks for TOTP while a verified passkey provides the alternative strong sign-in');
	const pendingLogin=await api('/login/passkey/start',{email:identity.email},200,true),pendingAssertion=await credential(pendingLogin);
	settings=await api('/account/security');await api('/account/security/passkeys/'+settings.passkeys[0].id+'/remove',{password:identity.password,code:recovery[0],confirmed:true});
	await api('/login/passkey/finish',pendingAssertion,400,true);
	assert.equal((await api('/account/security')).passkeys.length,0);
	await api('/logout',{});await api('/login/passkey/start',{email:identity.email},400,true);
	console.log('PASS: Removing a passkey requires reauthentication and invalidates outstanding sign-in challenges');
	assert.deepEqual(errors,[]);
} finally {
	if(ws)ws.close();if(browser){browser.kill('SIGTERM');await new Promise(r=>browser.once('exit',r));}await rm(profile,{recursive:true,force:true});
}
