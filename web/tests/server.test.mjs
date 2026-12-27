import assert from 'node:assert/strict'
import {test} from 'node:test'
import {execFileSync,spawnSync} from 'node:child_process'
import {randomBytes,createHash,X509Certificate} from 'node:crypto'
import {mkdtemp,readFile,writeFile,rm} from 'node:fs/promises'
import {join} from 'node:path'
import {tmpdir} from 'node:os'
import {chromium} from 'playwright-core'
import {binary,launch,keyHeaders,owner} from './service.mjs'
import {client,endpoint} from './lan.mjs'

test('LAN · HTTPS only, fixed DNS, local login, restart, file and account revocation',async()=>{
  const dir=await mkdtemp(join(tmpdir(),'sharilla-lan-'))
  let app,browser
  try{
    const host='kb.studio.test',ip='127.0.0.2'
    const {origin,args,port}=await endpoint(ip,host)
    const cert=join(dir,'cert.pem'),key=join(dir,'key.pem'),file=join(dir,'owner.key')
    const openssl=process.env.OPENSSL||(process.platform==='win32'?'C:/Program Files/Git/usr/bin/openssl.exe':'openssl')
    execFileSync(openssl,['req','-x509','-newkey','rsa:2048','-nodes','-days','1','-subj','/CN='+host,
      '-addext','subjectAltName=DNS:'+host,'-keyout',key,'-out',cert],{windowsHide:true,stdio:'pipe'})
    const ca=await readFile(cert)
    const spki=createHash('sha256').update(new X509Certificate(ca).publicKey.export({format:'der',type:'spki'})).digest('base64')
    const fetch=client(ca,(name,opts,done)=>{
      assert.equal(name,host)
      if(opts.all)done(null,[{address:ip,family:4}])
      else done(null,ip,4)
    })
    const secret=randomBytes(32).toString('base64url')
    await writeFile(file,secret+'\n',{mode:0o600})
    const tls=['--tls-cert',cert,'--tls-key',key]
    for(const flags of [args,tls,[...args,...tls,'--port','1234'],
      [...args.slice(0,3),origin.replace('https','http'),...tls],
      [...args.slice(0,3),origin.replace(host,'other.test'),...tls],
      [...args,...tls,'--issuer',origin,'--client','x','--reader','x'],
      [...args,...tls,'--client-secret-file',file]]){
      const res=spawnSync(binary,['--db',':memory:',...flags],{
        windowsHide:true,timeout:5000,env:{...process.env,SHARILLA_OWNER_KEY:owner}})
      assert.ifError(res.error)
      assert.ok(res.status>0)
    }
    const start=()=>launch(join(dir,'local.db'),...args,...tls,'--files',join(dir,'files'),'--owner-key-file',file)
    app=await start()
    assert.equal(app.url,origin)
    await assert.rejects(globalThis.fetch('http://'+ip+':'+port+'/healthz'))
    const health=origin+'/healthz'
    assert.equal((await fetch(health)).status,200)
    for(const headers of [{Host:'evil.test','X-Forwarded-Host':new URL(origin).host},{Origin:'https://evil.test'}]){
      assert.equal((await fetch(health,{headers})).status,403)
    }
    async function call(path,token,data,status=200,method=data?'POST':'GET'){
      const raw=Buffer.isBuffer(data)
      const r=await fetch(origin+path,{method,headers:{...(token?keyHeaders(token):{}),Origin:origin,
        'Content-Type':raw?'application/octet-stream':'application/json'},
        body:data?(raw?data:JSON.stringify(data)):undefined})
      assert.equal(r.status,status,path)
      assert.equal(r.headers.get('cache-control'),'no-store')
      if(status===200)return r.headers.get('content-type').includes('json')?r.json():r.text()
    }
    const admin='/api/v1/admin',pages='/api/v1/pages',drafts='/api/v1/drafts'
    await call(admin,owner,null,403)
    const change=data=>call(admin,secret,data,204)
    const login='anna',password=randomBytes(24).toString('base64url')
    await change({action:'account',kind:'member',login,password})
    await change({action:'group',name:'QA',permission:'editor'})
    const grant={action:'membership',login,team:'QA',add:true}
    await change(grant)
    const auth=async()=>(await call('/auth/local',null,{login,password})).session
    const writer=await auth()
    await call(admin,writer,null,403)
    const stamp=(await call(pages,writer)).spaces[0].stamp
    const draft={space_id:'main',title:'Памятка',body:'',stamp,base_revision:0}
    const path=drafts+'/'+(await call(drafts,writer,draft)).id
    const f=await call(path+'/files?name=note.txt',writer,Buffer.from('test attachment'))
    await call(path+'?version=1',writer,{...draft,body:'Первая смена\n\n![Файл](sharilla-file:'+f.id+')'},200,'PUT')
    const page=pages+'/'+(await call(path+'/publish',writer,{version:2})).id
    const url=page+'/files/'+f.id
    assert.equal(await call(url,writer),'test attachment')
    await app.stop()
    app=null
    app=await start()
    assert.equal(app.url,origin)
    const fresh=await auth()
    assert.equal(await call(url,fresh),'test attachment')
    browser=await chromium.launch({channel:'chrome',headless:true,args:['--ignore-certificate-errors-spki-list='+spki,
      '--host-resolver-rules=MAP '+host+' '+ip,'--no-proxy-server']})
    const p=await browser.newPage()
    p.setDefaultTimeout(10000)
    await p.goto(origin)
    await p.locator('#login').fill(login)
    await p.locator('#key').fill(password)
    await p.getByText('Войти',{exact:true}).click()
    await p.getByText('Первая смена',{exact:true}).waitFor()
    await change({...grant,add:false})
    await call(page,fresh,null,404)
    await call(url,fresh,null,404)
    await change({action:'enabled',login,enabled:false})
    await call(url,fresh,null,401)
    assert.equal(await call(url,secret),'test attachment')
  }finally{
    await browser?.close()
    await app?.stop()
    await rm(dir,{recursive:true,force:true,maxRetries:5})
  }
})
