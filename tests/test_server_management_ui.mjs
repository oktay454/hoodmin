/* Isolated static UI with a simulated API. No real accounts, hosts or commands. */
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile,mkdir,mkdtemp,rm,writeFile} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {spawn} from 'node:child_process';

const base=new URL('../crates/manager/web/',import.meta.url);
const catalog=JSON.parse(await readFile(new URL('../crates/protocol/contract-catalog.json',import.meta.url)));
const id='11111111-1111-4111-8111-111111111111',name='Sınama İstanbul';
const command=`bash <(QA_ONLY_INSTALLER) --authorization "sample-only"`;
const settings={HttpAccessManager:{BaseUrl:'https://qa.example.invalid',Authorization:'Bearer sample-only'},ManagementSecret:'sample-only'};
const servers=[{id,name,host:'vpn.example.invalid',port:443,seen:'—',status:'Çevrimdışı',online:false,cpu:0,memory:0,sessions:0}];
let browser,ws,seq=0,deletions=0,role='owner';
let keys=[],codeCount=0,removedKeys=0,writes=0;
const pending=new Map(),errors=[];
const profile=await mkdtemp(tmpdir()+'/hoodmin-server-ui-');
const server=createServer(async(req,res)=>{
	try {
		if(req.url.startsWith('/api/manage')) {
			const path=req.url.slice('/api/manage'.length);let data;
			if(req.method==='POST') {writes++;let body='';for await(const part of req)body+=part;data=JSON.parse(body);}
			let output={};let status=200;
			if(path==='/me')output={email:'qa@example.invalid',tenant_name:'QA',role,csrf:'sample-only'};
			else if(path==='/tokens' && req.method==='POST') {keys=[{id:'22222222-2222-4222-8222-222222222222',name:data.name+' 1',key:'vh://qa-first-only'},{id:'33333333-3333-4333-8333-333333333333',name:data.name+' 2',key:'vh://qa-second-only'}];output={keys};}
			else if(path.startsWith('/tokens?'))output={items:keys.map(key=>({...key,server_id:id,sent:0,received:0})),page:0,hasMore:false};
			else if(path==='/views/tokens')output={servers,profiles:[]};
			else if(path==='/integrations')output={enabled:true};
			else if(path==='/account/security')output={totp_enabled:true,recovery_remaining:9,passkeys:[{id,name:'QA key',created_at:'2026-12-05T00:00:00Z'}]};
			else if(path.endsWith('/access-code')){codeCount++;output={value:'19ABCDEFGHIJKLMNOPQR'};}
			else if(path.endsWith('/access-codes/clear')){codeCount=0;output={ok:true};}
			else if(path.startsWith('/tokens/') && path.endsWith('/remove')){
				const key=keys.find(k=>path.includes(k.id));
				if(!key||data.name!==key.name||!data.confirmed){status=400;output={error:'Onay için kayıt adını tam olarak yazın.'};}
				else{removedKeys++;keys=keys.filter(k=>k.id!==key.id);output={ok:true};}
			}
			else if(path.endsWith('/key'))output={value:keys[0].key};
			else if(path==='/schema')output={catalog,policy:{isPremium:true},management:{}};
			else if(path==='/notifications')output={channels:[],deliveries:[]};
			else if(path.startsWith('/server-profiles?'))output={items:[],page:0,hasMore:false};
			else if(path.endsWith('/routing'))output={name,base_code:'qa',policy:{serverLocation:'QA'},advertisement:{}};
			else if(path.endsWith('/destinations'))output={items:[]};
			else if(path.endsWith('/autosign'))output={id,name,order:{domain:'vpn.example.invalid',status:'Succeeded',last_attempt:'2026-12-04T15:25:06Z',last_success:'2026-12-04T15:25:41Z',expires_at:'2027-03-04T14:26:54Z',next_due:'2026-12-05T03:25:42Z',message:'Tamamlandı.',version:'qa',enabled:true,staging:false}};
			else if(path.endsWith('/configuration'))output={name,base_code:'qa',settings:{},status:{configCode:'qa',cpuUsage:25,sessionCount:3,availableMemory:104857600,tunnelSpeed:{sent:100,received:200}}};
			else if(path.endsWith('/server-profile'))output={name,members:1,profiles:[],version:'qa'};
			else if(path.startsWith('/views/servers'))output={servers,farms:[],page:1,query:'',more:false};
			else if(path.endsWith('/certificates'))output={id,name,base_code:'qa',certificates:[['vpn.example.invalid','2027-12-03T02:11:51+00:00','AA:BB']]};
			else if(path.endsWith('/installation'))output={id,name,settings,commands:[command,''],jobs:[]};
			else if(path.endsWith('/remove')) {
				if(req.method==='POST') {
					deletions++;
					if(data.name!==name) {status=400;output={error:'Onay için sunucu adını tam olarak yazın.'};}
					else {servers.splice(servers.findIndex(s=>s.id===id),1);output={ok:true};}
				} else output={id,name};
			} else if(path==='/servers' && req.method==='POST')output={id,settings,commands:[command,'']};
			else if(path==='/servers')output={items:servers};
			else {status=404;output={error:'Missing QA endpoint'};}
			res.writeHead(status,{'Content-Type':'application/json','Cache-Control':'no-store'});res.end(JSON.stringify(output));return;
		}
		const file=req.url.startsWith('/assets/')?req.url.slice(1):'index.html';
		if(file.includes('..')){res.writeHead(404);res.end();return;}
		const data=await readFile(new URL(file,base));
		res.writeHead(200,{'Content-Type':file.endsWith('.js')?'text/javascript':file.endsWith('.json')?'application/json':file.endsWith('.css')?'text/css':'text/html'});res.end(data);
	} catch {res.writeHead(500);res.end();}
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));
const origin='http://127.0.0.1:'+server.address().port;
function c(method,params={}) {
	const id=++seq;
	return new Promise((resolve,reject)=>{
		const timer=setTimeout(()=>{pending.delete(id);reject(Error('CDP timeout: '+method));},10000);
		pending.set(id,{resolve:value=>{clearTimeout(timer);resolve(value);},reject:error=>{clearTimeout(timer);reject(error);}});
		ws.send(JSON.stringify({id,method,params}));
	});
}
async function evaluate(expression) {
	const result=await c('Runtime.evaluate',{expression,awaitPromise:true,returnByValue:true});
	assert(!result.exceptionDetails,result.exceptionDetails?.exception?.description || 'Browser evaluation failed');
	return result.result.value;
}
async function wait(expression) {
	for(let i=0;i<80;i++){if(await evaluate(`document.querySelector("#app")?.getAttribute("aria-busy")!=="true" && (${expression})`))return;await new Promise(r=>setTimeout(r,100));}
	throw Error('Browser condition timed out: '+expression+'; '+JSON.stringify(await evaluate(`({dialogs:Array.from(document.querySelectorAll('dialog')).map(d=>d.innerText),rows:document.querySelectorAll('tbody tr').length})`)));
}
async function navigate(path,condition='!!document.querySelector("main h1")') {
	await c('Page.navigate',{url:origin+path});await wait(condition);
}
async function checkHelp(scope, expected, context) {
	const before=writes;
	const buttons=await evaluate(`(()=>{
		const scope=document.querySelector(${JSON.stringify(scope)});
		return Array.from(scope.querySelectorAll('.help-trigger')).map(button=>{
			const parent=button.parentElement,caption=parent.querySelector(':scope>span,:scope>label');
			const r=button.getBoundingClientRect(),p=parent.getBoundingClientRect(),c=caption?.getBoundingClientRect();
			const rtl=getComputedStyle(parent).direction==='rtl',gap=c && (rtl ? c.left-r.right : r.left-c.right);
			return {name:button.getAttribute('aria-label'),caption:caption?.textContent,
				anchored:parent.matches('h2.spa-title-help,.spa-field-heading'),
				circle:Math.abs(r.width-r.height)<1 && r.width>=22 && r.width<=28 && getComputedStyle(button).borderRadius==='50%',
				aligned:c && Math.abs((r.top+r.height/2)-(c.top+c.height/2))<2 && gap>=6 && gap<=10,
				contained:r.left>=p.left-1 && r.right<=p.right+1,
				accessible:button.type==='button' && !button.disabled && button.getAttribute('aria-haspopup')==='dialog',
				labelled:!parent.matches('.spa-field-heading') || !!document.getElementById(caption?.htmlFor)};
		});
	})()`);
	assert.equal(buttons.length,expected,context);
	for(const button of buttons)assert(button.anchored && button.circle && button.aligned && button.contained && button.accessible && button.labelled && button.name.includes(button.caption),context+': '+JSON.stringify(button));
	for(let i=0;i<buttons.length;i++) {
		const count=await evaluate('document.querySelectorAll("dialog[open]").length');
		const values=await evaluate(`Array.from(document.querySelector(${JSON.stringify(scope)}).querySelectorAll('input,select,textarea')).map(input=>[input.name,input.value,input.checked])`);
		await evaluate(`window.qaHelp=document.querySelector(${JSON.stringify(scope)}).querySelectorAll('.help-trigger')[${i}];window.qaHelp.focus()`);
		await c('Input.dispatchKeyEvent',{type:'keyDown',key:'Enter',code:'Enter',windowsVirtualKeyCode:13,text:'\r',unmodifiedText:'\r'});
		await c('Input.dispatchKeyEvent',{type:'keyUp',key:'Enter',code:'Enter',windowsVirtualKeyCode:13});
		await wait('!!document.querySelector("dialog.spa-help-modal[open]")').catch(error=>{throw Error(context+': '+error.message);});
		assert(await evaluate(`(()=>{const d=document.querySelector('dialog.spa-help-modal');return d.querySelector('.spa-help-body').textContent.length>30 && d.getAttribute('aria-label')===window.qaHelp.getAttribute('aria-label') && d.scrollWidth<=d.clientWidth+1 && d.getBoundingClientRect().width<=560 && d.getBoundingClientRect().right<=innerWidth+1;})()`),context+': help dialog');
		if(i%2)await evaluate('document.querySelector("dialog.spa-help-modal header button").click()');
		else {
			await c('Input.dispatchKeyEvent',{type:'keyDown',key:'Escape',code:'Escape',windowsVirtualKeyCode:27});
			await c('Input.dispatchKeyEvent',{type:'keyUp',key:'Escape',code:'Escape',windowsVirtualKeyCode:27});
		}
		await wait('!document.querySelector("dialog.spa-help-modal")');
		assert.equal(await evaluate('document.querySelectorAll("dialog[open]").length'),count,context+': enclosing dialog retained');
		assert(await evaluate('document.activeElement===window.qaHelp'),context+': focus restored');
		assert.deepEqual(await evaluate(`Array.from(document.querySelector(${JSON.stringify(scope)}).querySelectorAll('input,select,textarea')).map(input=>[input.name,input.value,input.checked])`),values,context+': fields unchanged');
	}
	assert.equal(writes,before,context+': help must not submit a form or change data');
}
async function allHelpLayouts() {
	const contexts=[
		['/servers',null,1],
		['/servers/'+id+'/configuration',null,1],
		['/servers/'+id+'/routing',null,1],
		['/servers/'+id+'/autosign',null,1],
		['/servers/'+id+'/installation',null,1],
		['/access-keys',null,1],
		['/access-keys','Erişim kodları',1],
		['/server-profiles','Profil oluştur',1],
		['/farms/'+id+'/destinations','Yayım hedefi ekle',2],
		['/notifications',null,1],
		['/notifications','E-posta ekle',1],
		['/account',null,2],
		['/integrations',null,1],
	];
	assert.equal(contexts.reduce((sum,[,,count])=>sum+count,0),15);
	for(const locale of ['tr','en','ar']) {
		const dict=JSON.parse(await readFile(new URL('assets/locales/'+locale+'.json',base)));
		for(const theme of ['light','dark']) {
			await evaluate(`localStorage.setItem('hoodmin.language',${JSON.stringify(locale)});localStorage.setItem('hoodmin.theme',${JSON.stringify(theme)})`);
			for(const width of [1440,390,320]) {
				await c('Emulation.setDeviceMetricsOverride',{width,height:1000,deviceScaleFactor:1,mobile:width<800});
				for(const [path,open,count] of contexts) {
					await navigate(path);
					if(open) {
						await evaluate(`Array.from(document.querySelectorAll('main button')).find(button=>button.textContent===${JSON.stringify(dict[open] || open)}).click()`);
						await wait('!!document.querySelector("dialog[open]")');
					}
					const scope=open?'dialog[open]':'main';
					await checkHelp(scope,count,`${locale}/${theme}/${width}/${path}/${open || 'page'}`);
					assert(await evaluate('document.documentElement.scrollWidth<=innerWidth+1'),`${locale}/${theme}/${width}/${path}: page overflow`);
					if(open)assert(await evaluate('document.querySelector("dialog").scrollWidth<=document.querySelector("dialog").clientWidth+1'),`${path}: form overflow`);
					if(locale==='tr' && theme==='dark' && width===1440 && path.endsWith('/configuration') || locale==='ar' && theme==='dark' && width===390 && open==='Yayım hedefi ekle') {
						await writeFile(`work/server-management-ui/help-${locale}-${width}.png`,Buffer.from((await c('Page.captureScreenshot',{format:'png'})).data,'base64'));
					}
					if(open){await evaluate('document.querySelector("dialog[open]").close()');await wait('!document.querySelector("dialog")');}
				}
				console.log(`PASS: All 15 help locations, contextual labels, keyboard/focus, safe nested dialogs and form values: ${locale}/${theme}/${width}`);
			}
		}
	}
	await evaluate("localStorage.setItem('hoodmin.language','tr');localStorage.setItem('hoodmin.theme','dark')");
	await c('Emulation.setDeviceMetricsOverride',{width:1440,height:1000,deviceScaleFactor:1,mobile:false});
}
try {
	browser=spawn('chromium',['--headless','--no-sandbox','--disable-gpu','--disable-dev-shm-usage','--no-first-run',
		'--remote-debugging-port=0','--user-data-dir='+profile,'about:blank'],{stdio:'ignore'});
	let debug;
	for(let i=0;i<80;i++){try {debug=Number((await readFile(profile+'/DevToolsActivePort','utf8')).split('\n')[0]);break;}catch{await new Promise(r=>setTimeout(r,100));}}
	assert(debug,'QA Chromium did not start');
	const tabs=await(await fetch('http://127.0.0.1:'+debug+'/json')).json();
	ws=new WebSocket(tabs.find(tab=>tab.type==='page').webSocketDebuggerUrl);
	await new Promise(r=>ws.addEventListener('open',r,{once:true}));
	ws.addEventListener('message',event=>{
		const message=JSON.parse(event.data);
		if(message.id){const task=pending.get(message.id);pending.delete(message.id);if(task)message.error?task.reject(Error(message.error.message)):task.resolve(message.result);}
		else if(message.method==='Runtime.exceptionThrown')errors.push(message.params.exceptionDetails.exception?.description || message.params.exceptionDetails.text);
	});
	await c('Runtime.enable');await c('Page.enable');await c('Page.bringToFront');
	await c('Emulation.setTimezoneOverride',{timezoneId:'Europe/Istanbul'});
	await c('Emulation.setDeviceMetricsOverride',{width:1440,height:1000,deviceScaleFactor:1,mobile:false});
	await navigate('/servers/'+id+'/certificates');
	assert.equal(await evaluate('document.querySelector(".sidebar a[aria-current=page]").getAttribute("href")'),'/servers');
	assert.equal(await evaluate('document.querySelector(".spa-tabs a[aria-current=page]").getAttribute("href")'),'/servers/'+id+'/certificates');
	for(const locale of ['tr','en','ar']) {
		if(await evaluate('document.documentElement.lang')!==locale) {
		await evaluate(`document.querySelector('select[aria-label]').value='${locale}';document.querySelector('select[aria-label]').dispatchEvent(new Event('change',{bubbles:true}))`);
		}
		await wait(`document.documentElement.lang==='${locale}' && !!document.querySelector('time')`);
		assert.equal(await evaluate('document.querySelector("time").textContent'),'2027/12/03 05:11:51');
		assert.equal(await evaluate('document.documentElement.dir'),locale==='ar'?'rtl':'ltr');
	}
	console.log('PASS: certificate date format and local timezone in Turkish/English/Arabic');
	await navigate('/servers/'+id+'/autosign','!!document.querySelector(".spa-title-help")');
	for(const language of ['tr','en','ar']) {
		if(await evaluate('document.documentElement.lang')!==language) {
			await evaluate(`document.querySelector('select[aria-label]').value='${language}';document.querySelector('select[aria-label]').dispatchEvent(new Event('change',{bubbles:true}))`);
			await wait(`document.documentElement.lang==='${language}' && !!document.querySelector('.spa-title-help')`);
		}
		for(const theme of ['light','dark']) {
			if(await evaluate('document.documentElement.dataset.theme')!==theme)await evaluate('document.querySelector(".theme-toggle").click()');
			assert(await evaluate(`(()=>{const selected=document.querySelector('.spa-tabs [aria-current=page]'),other=document.querySelector('.spa-tabs a:not([aria-current])');return selected.href.endsWith('/autosign') && selected.classList.contains('active') && getComputedStyle(selected).backgroundColor!==getComputedStyle(other).backgroundColor;})()`));
			assert(await evaluate(`(()=>{const tab=document.querySelector('.spa-tabs a').getBoundingClientRect(),remove=document.querySelector('.spa-server-toolbar>.danger-outline').getBoundingClientRect();return Math.abs(tab.top-remove.top)<2 && Math.abs(tab.height-remove.height)<2;})()`));
		}
		assert(await evaluate('!!document.querySelector(".spa-title-help>.help-trigger") && !document.querySelector(".spa-title-help").parentElement.querySelector(":scope>button.help-trigger")'));
		await evaluate('document.querySelector(".spa-title-help .help-trigger").click()');await wait('!!document.querySelector("dialog")');
		assert(await evaluate('document.querySelector("dialog p").textContent.length>30'));
		await evaluate('document.querySelector("dialog").close()');
		assert.equal(await evaluate('document.querySelector("time").textContent'),'2026/12/04 18:25:06');
	}
	await evaluate(`document.querySelector('select[aria-label]').value='tr';document.querySelector('select[aria-label]').dispatchEvent(new Event('change',{bubbles:true}))`);
	await wait('document.documentElement.lang==="tr" && !!document.querySelector(".spa-title-help")');
	await mkdir('work/server-management-ui',{recursive:true});
	await writeFile('work/server-management-ui/autosign.png',Buffer.from((await c('Page.captureScreenshot',{format:'png'})).data,'base64'));
	console.log('PASS: AutoSign selection, contextual help, delete toolbar alignment, local dates and both themes in all languages');

	await evaluate(`document.querySelector('select[aria-label]').value='tr';document.querySelector('select[aria-label]').dispatchEvent(new Event('change',{bubbles:true}))`);
	await wait('document.documentElement.lang==="tr" && !!document.querySelector("time")');
	await mkdir('work/server-management-ui',{recursive:true});
	await writeFile('work/server-management-ui/certificates.png',Buffer.from((await c('Page.captureScreenshot',{format:'png'})).data,'base64'));
	await navigate('/servers/'+id+'/installation','!!document.querySelector(".spa-copy-field textarea")');
	assert.equal(await evaluate('document.querySelector(".spa-copy-field textarea").value'),command);
	assert.equal(await evaluate('document.querySelector(".spa-installation details").open'),false);
	await evaluate(`Object.defineProperty(navigator.clipboard,'writeText',{configurable:true,value:async text=>{window.qaCopied=text;}});document.querySelector('.spa-copy-field button').click()`);
	await wait(`window.qaCopied===${JSON.stringify(command)}`);
	assert(await evaluate('!document.querySelector(".spa-copy-field textarea").value.startsWith("{")'));
	await c('Emulation.setDeviceMetricsOverride',{width:390,height:844,deviceScaleFactor:1,mobile:true});
	assert(await evaluate('document.documentElement.scrollWidth<=window.innerWidth+1'));
	await c('Emulation.setDeviceMetricsOverride',{width:1440,height:1000,deviceScaleFactor:1,mobile:false});
	await writeFile('work/server-management-ui/installation.png',Buffer.from((await c('Page.captureScreenshot',{format:'png'})).data,'base64'));
	console.log('PASS: standalone copyable command, separate JSON settings and bounded mobile layout');
	await navigate('/servers/'+id+'/configuration','!!document.querySelector(".spa-details")');
	assert(await evaluate('document.querySelector(".spa-details").innerText.includes("25") && document.querySelector(".spa-details").innerText.includes("MiB")'));
	assert(await evaluate('!Array.from(document.querySelectorAll("main pre")).some(node=>node.textContent.includes("configCode"))'));
	assert.equal(await evaluate('document.querySelector(".spa-tabs .active").getAttribute("href")'),'/servers/'+id+'/configuration');
	await navigate('/farms/'+id+'/server-profile','!!document.querySelector(".spa-tabs")');
	assert.equal(await evaluate('document.querySelector(".sidebar a[aria-current=page]").getAttribute("href")'),'/farms');
	assert.equal(await evaluate('document.querySelector(".spa-tabs .active").getAttribute("href")'),'/farms/'+id+'/server-profile');
	await navigate('/access-keys','!!document.querySelector("tbody")');
	assert.equal(await evaluate('document.querySelector(".sidebar a[aria-current=page]").getAttribute("href")'),'/access-keys');
	await evaluate(`Array.from(document.querySelectorAll('main button')).find(button=>button.textContent==='Anahtar oluştur').click()`);
	await wait('!!document.querySelector("dialog input[name=name]")');
	await evaluate(`document.querySelector('dialog input[name=name]').value='İstanbul <script>bad()</script>';document.querySelector('dialog input[name=count]').value='2';document.querySelector('dialog form').requestSubmit()`);
	await wait('document.querySelectorAll("dialog").length===2');
	await evaluate('Array.from(document.querySelectorAll("dialog")).at(-1).querySelector(".primary").click()');
	await wait('document.querySelectorAll("dialog .spa-key-card").length===2 && document.querySelectorAll("dialog").length===1');
	assert.equal(await evaluate('document.querySelectorAll("dialog script").length'),0);
	assert(await evaluate('document.querySelector("dialog .spa-key-card h3").textContent.includes("<script>")'));
	assert.deepEqual(await evaluate('Array.from(document.querySelectorAll("dialog .spa-key-card textarea")).map(node=>node.value)'),[keys[0].id,keys[0].key,keys[1].id,keys[1].key]);
	await evaluate(`Object.defineProperty(navigator.clipboard,'writeText',{configurable:true,value:async text=>{window.qaCopied=text;}});document.querySelector('.spa-key-summary button').click()`);
	await wait(`window.qaCopied===${JSON.stringify('vh://qa-first-only\nvh://qa-second-only')}`);
	await writeFile('work/server-management-ui/key-results-light.png',Buffer.from((await c('Page.captureScreenshot',{format:'png'})).data,'base64'));

	for(const locale of ['tr','en','ar']) {
		await evaluate('document.querySelector("dialog").close()');
		if(await evaluate('document.documentElement.lang')!==locale) {
		await evaluate(`document.querySelector('select[aria-label]').value='${locale}';document.querySelector('select[aria-label]').dispatchEvent(new Event('change',{bubbles:true}))`);
		}
		await wait(`document.documentElement.lang==='${locale}' && document.querySelector('tbody button')`);
		await evaluate('document.querySelector("tbody button").click()');
		await wait('!!document.querySelector("dialog .spa-secret-result")');
		assert.equal(await evaluate('document.querySelector("dialog textarea").value'),keys[0].key);
		await c('Emulation.setDeviceMetricsOverride',{width:390,height:844,deviceScaleFactor:1,mobile:true});
		assert(await evaluate('document.documentElement.scrollWidth<=window.innerWidth+1'));
		await c('Emulation.setDeviceMetricsOverride',{width:1440,height:1000,deviceScaleFactor:1,mobile:false});
	}
	await evaluate('document.querySelector("dialog").close()');
	await evaluate(`document.querySelector('select[aria-label]').value='tr';document.querySelector('select[aria-label]').dispatchEvent(new Event('change',{bubbles:true}))`);
	await wait('document.documentElement.lang==="tr" && !!document.querySelector("tbody")');
	console.log('PASS: structured access-key cards, safe text, clipboard, status fields, active navigation/tabs and RTL/mobile layout');
	await navigate('/access-keys','!!document.querySelector(".spa-token-actions")');
	for(const locale of ['tr','en','ar']) {
		const dictionary=JSON.parse(await readFile(new URL('assets/locales/'+locale+'.json',base)));
		for(const theme of ['light','dark']) {
			await evaluate(`localStorage.setItem('hoodmin.theme',${JSON.stringify(theme)});localStorage.setItem('hoodmin.language',${JSON.stringify(locale)})`);
			await c('Page.reload');await wait(`document.documentElement.lang===${JSON.stringify(locale)} && !!document.querySelector('.spa-token-actions')`);
			assert(await evaluate(`(()=>{const buttons=Array.from(document.querySelector('.spa-token-actions').children).map(n=>n.getBoundingClientRect());return buttons.length===6 && buttons.slice(0,3).every(n=>Math.abs(n.top-buttons[0].top)<2) && buttons.slice(3).every(n=>Math.abs(n.top-buttons[3].top)<2) && buttons.every(n=>Math.abs(n.height-buttons[0].height)<2);})()`));
			await evaluate(`Array.from(document.querySelector('.spa-token-actions').children).find(b=>b.textContent===${JSON.stringify(dictionary['Erişim kodları'])}).click()`);
			await wait('!!document.querySelector("dialog .spa-title-help .help-trigger")');
			assert(await evaluate(`document.querySelector('dialog').textContent.includes('vh://') && document.querySelector('dialog').textContent.includes(${JSON.stringify(dictionary['Mevcut erişim kodu sayısı'])})`));
			assert(!await evaluate('!!document.querySelector("dialog pre")'));
			await evaluate('document.querySelector("dialog").close()');await wait('!document.querySelector("dialog") && !!document.querySelector(".spa-token-actions")');
		}
	}
	await evaluate("localStorage.setItem('hoodmin.theme','dark');localStorage.setItem('hoodmin.language','tr')");await c('Page.reload');await wait('document.documentElement.lang==="tr" && !!document.querySelector(".spa-token-actions")');
	await writeFile('work/server-management-ui/token-actions.png',Buffer.from((await c('Page.captureScreenshot',{format:'png'})).data,'base64'));
	await evaluate("Array.from(document.querySelector('.spa-token-actions').children).find(b=>b.textContent==='Erişim kodları').click()");
	await writeFile('work/server-management-ui/access-code-help.png',Buffer.from((await c('Page.captureScreenshot',{format:'png'})).data,'base64'));
	await evaluate("Array.from(document.querySelector('dialog').querySelectorAll('button')).find(b=>b.textContent==='Kod oluştur').click()");await wait('document.querySelectorAll("dialog").length===2');await evaluate('Array.from(document.querySelectorAll("dialog")).at(-1).querySelector(".primary").click()');
	await wait('!!document.querySelector("dialog .spa-copy-field textarea")');assert.equal(await evaluate('document.querySelector("dialog .spa-copy-field textarea").value'),'19ABCDEFGHIJKLMNOPQR');assert.equal(codeCount,1);
	await evaluate("Array.from(document.querySelector('dialog').querySelectorAll('button')).find(b=>b.textContent==='Tüm erişim kodlarını iptal et').click()");await wait('document.querySelectorAll("dialog").length===2');await evaluate('Array.from(document.querySelectorAll("dialog")).at(-1).querySelector(".primary").click()');await wait('!!document.querySelector("dialog [role=status]")');assert.equal(codeCount,0);
	await evaluate('document.querySelector("dialog").close()');await wait('!document.querySelector("dialog") && !!document.querySelector(".spa-token-actions")');
	await evaluate('document.querySelector(".spa-token-actions .danger-outline").click()');await wait('!!document.querySelector("dialog input[name=name]")');await evaluate('document.querySelector("dialog").close()');await wait('!document.querySelector("dialog")');assert.equal(removedKeys,0);
	await evaluate('document.querySelector(".spa-token-actions .danger-outline").click()');await wait('!!document.querySelector("dialog input[name=name]")');await evaluate(`document.querySelector('dialog input[name=name]').value=${JSON.stringify(keys[0].name)};document.querySelector('dialog form').requestSubmit()`);await wait('!document.querySelector("dialog") && document.querySelectorAll("tbody tr").length===1');assert.equal(removedKeys,1);
	await navigate('/integrations','!!document.querySelector(".spa-title-help")');assert.equal(await evaluate('document.querySelector(".help-trigger").parentElement.tagName'),'H2');assert(!await evaluate('!!document.querySelector(".spa-card>.help-trigger")'));
	console.log('PASS: aligned token action grid, access-code instructions/create/revoke, typed removal and integration help in all themes/languages');
	for(const locale of ['tr','en','ar']) {
		const dict=JSON.parse(await readFile(new URL('assets/locales/'+locale+'.json',base)));
		await evaluate(`localStorage.setItem('hoodmin.language',${JSON.stringify(locale)})`);
		await navigate('/account','!!document.querySelector("main .spa-title-help")');
		assert(await evaluate(`document.querySelector('main').innerText.includes(${JSON.stringify(dict['Hesap güvenliği'])}) && document.querySelector('main').innerText.includes(${JSON.stringify(dict['Kalan kurtarma kodu'])})`));
		await evaluate(`Array.from(document.querySelectorAll('main button')).find(b=>b.textContent===${JSON.stringify(dict['TOTP kapat'])}).click()`);
		await wait('!!document.querySelector("dialog input[name=password]")');
		assert(await evaluate('!!document.querySelector("dialog input[name=code]") && !!document.querySelector("dialog button.danger")'));
		await evaluate('document.querySelector("dialog").close()');await wait('!document.querySelector("dialog")');
		await c('Emulation.setDeviceMetricsOverride',{width:390,height:844,deviceScaleFactor:1,mobile:true});
		assert(await evaluate('document.documentElement.scrollWidth<=innerWidth+1'));
		await c('Emulation.setDeviceMetricsOverride',{width:1440,height:1000,deviceScaleFactor:1,mobile:false});
	}
	await evaluate("localStorage.setItem('hoodmin.language','tr')");
	console.log('PASS: account factors, contextual security help, reauthentication fields and mobile/RTL layout in three languages');
	await allHelpLayouts();
	await navigate('/servers','!!document.querySelector("tbody")');
	assert(await evaluate('!!document.querySelector("tbody a[href$=installation]") && !!document.querySelector("tbody button.danger-outline")'));
	assert(await evaluate(`(()=>{const items=Array.from(document.querySelector('.spa-server-actions').children).map(node=>node.getBoundingClientRect());return items.every(item=>Math.abs(item.top-items[0].top)<2);})()`));
	await writeFile('work/server-management-ui/server-actions.png',Buffer.from((await c('Page.captureScreenshot',{format:'png'})).data,'base64'));

	await evaluate(`Array.from(document.querySelectorAll('main button')).find(button=>button.textContent==='Sunucu ekle').click()`);
	await wait('!!document.querySelector("dialog input[name=name]")');
	await evaluate(`document.querySelector('dialog input[name=name]').value='New QA';document.querySelector('dialog input[name=host]').value='new.example.invalid';document.querySelector('dialog form').requestSubmit()`);
	await wait('document.querySelectorAll("dialog").length===2');
	await evaluate('Array.from(document.querySelectorAll("dialog")).at(-1).querySelector(".primary").click()');
	await wait('!!document.querySelector("dialog .spa-copy-field textarea") && document.querySelectorAll("dialog").length===1');
	assert.equal(await evaluate('document.querySelector("dialog .spa-copy-field textarea").value'),command);
	await evaluate('document.querySelector("dialog").close()');
	console.log('PASS: server creation displays installation instructions outside JSON');
	await evaluate('document.querySelector("tbody button.danger-outline").click()');
	await wait('!!document.querySelector("dialog input[name=name]")');
	assert(await evaluate('document.querySelector("dialog").innerText.includes("geri alınamaz")'));
	await writeFile('work/server-management-ui/delete.png',Buffer.from((await c('Page.captureScreenshot',{format:'png'})).data,'base64'));
	await evaluate('document.querySelector("dialog").close()');assert.equal(deletions,0);
	await evaluate('document.querySelector("tbody button.danger-outline").click()');
	await evaluate(`document.querySelector('dialog input[name=name]').value='Wrong';document.querySelector('dialog form').requestSubmit()`);
	await wait('!!document.querySelector("dialog [role=alert]")');assert.equal(servers.length,1);
	await evaluate(`document.querySelector('dialog input[name=name]').value=${JSON.stringify(name)};document.querySelector('dialog form').requestSubmit()`);
	await wait('!document.querySelector("dialog") && location.pathname==="/servers" && document.querySelector("tbody").innerText.includes("Kayıt yok.")');
	assert.equal(servers.length,0);assert.equal(deletions,2);
	console.log('PASS: visible delete action, cancellation, typed-name validation and success navigation');
	servers.push({id,name,host:'vpn.example.invalid',port:443,status:'Çevrimdışı'});role='viewer';
	await navigate('/servers','!!document.querySelector("tbody")');
	assert(await evaluate('!document.querySelector("tbody button.danger-outline") && !document.querySelector("tbody a[href$=installation]")'));
	assert.deepEqual(errors,[]);
	console.log('PASS: read-only role hides destructive/secret actions; no browser exceptions');
} finally {
	if(ws)ws.close();
	if(browser && browser.exitCode===null){browser.kill('SIGTERM');await new Promise(r=>browser.once('exit',r));}
	server.closeAllConnections();await new Promise(r=>server.close(r));await rm(profile,{recursive:true,force:true});
}
