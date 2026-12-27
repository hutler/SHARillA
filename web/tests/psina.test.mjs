import {test} from 'node:test'
import assert from 'node:assert/strict'
import {join,resolve} from 'node:path'
import {pathToFileURL,fileURLToPath} from 'node:url'
import {randomBytes,createHash,X509Certificate} from 'node:crypto'
import {readFileSync,writeFileSync} from 'node:fs'
import {execFileSync} from 'node:child_process'
import {chromium} from 'playwright-core'
import {endpoint,client as httpsClient} from './lan.mjs'
import {launch,keyHeaders} from './service.mjs'

test('PSina · extension manifest',{skip:!process.env.PSINA_LAB},async()=>{
  const lab=resolve(process.env.PSINA_LAB)
  const manifest=fileURLToPath(new URL('../../integrations/psina/manifest.json',import.meta.url))
  const psina=join(lab,'target/debug',process.platform==='win32'?'psina.exe':'psina')
  execFileSync(psina,['extension-check',manifest],{windowsHide:true})
})

for(const web of [false,true])test('PSina · '+(web?'web OIDC':'native OIDC')+', browser MFA, read-only, global logout and offline owner',{skip:!process.env.PSINA_LAB},async()=>{
  const lab=resolve(process.env.PSINA_LAB)
  const previous=process.cwd()
  process.chdir(lab)
  const {withAccounts,totp}=await import(pathToFileURL(join(lab,'scripts/account-lab.mjs')))
  let stage='start PSina'
  try{
    await withAccounts(async({db,base,caFile,command,bootstrap,client,shutdown})=>{
      stage='account'
      const account=client()
      const link={studio:'tide',login:'owner',token:bootstrap('tide','owner')}
      const {seed,challenge}=(await account.post('setup',link)).body
      const password=randomBytes(32).toString('base64url')
      assert.equal((await account.post('activate',{...link,challenge,password,code:totp(seed)})).status,200)
      const lan=web?await endpoint():null
      const {client_id,client_secret}=web
        ?command('oidc-client','web',lan.origin+'/callback',lan.origin+'/backchannel')
        :command('oidc-client','native','http://127.0.0.1/callback')
      const flags=[]
      if(web){
        stage='disposable LAN web registration'
        const dns='https://kb.studio.test:8443'
        assert.ok(command('oidc-client','web',dns+'/callback',dns+'/backchannel').client_id)
        const secret=join(db.root,'web.secret')
        writeFileSync(secret,client_secret,{mode:0o600,flag:'wx'})
        flags.push(...lan.args,'--tls-cert',join(db.root,'tls','cert.pem'),'--tls-key',join(db.root,'tls','key.pem'),
          '--client-secret-file',secret)
      }
      const fetch=web?httpsClient(readFileSync(caFile)):globalThis.fetch
      const {rows:[{principal_id}]}=await db.migrator.query("SELECT principal_id FROM psina.local_accounts WHERE login='owner'")
      const cert=readFileSync(join(db.root,'tls','cert.pem'))
      const spki=createHash('sha256').update(new X509Certificate(cert).publicKey.export({format:'der',type:'spki'})).digest('base64')
      stage='start SHARillA'
      const app=await launch(':memory:','--files',join(db.root,'attachment-test'),'--issuer',base,'--client='+client_id,'--ca',caFile,'--reader',principal_id,...flags)
      let browser
      try{
        if(web){
          assert.equal(app.url,lan.origin)
          const res=await fetch(app.url+'/backchannel',{method:'POST',
            headers:{'Content-Type':'application/x-www-form-urlencoded'},body:'logout_token=invalid'})
          assert.equal(res.status,400)
        }
        const url=app.url+'/api/v1/pages'
        const publish=key=>fetch(url,{method:'POST',headers:{...keyHeaders(key),'Content-Type':'application/json'},
          body:JSON.stringify({title:'Проект',body:'Текст для читателя',base_revision:0})})
        assert.equal((await publish()).status,200)
        browser=await chromium.launch({channel:'chrome',headless:true,args:['--ignore-certificate-errors-spki-list='+spki,'--no-proxy-server']})
        const context=await browser.newContext()
        const page=await context.newPage()
        page.setDefaultTimeout(10000)
        const session=page.waitForResponse(r=>r.url()===app.url+'/auth/psina/finish',{timeout:25000}).catch(()=>null)
        stage='discovery and redirect'
        await page.goto(app.url)
        await page.getByText('Войти через PSina').click()
        stage='PSina MFA'
        for(const [name,text] of Object.entries({login:link.login,password,code:totp(seed,1)})){
          await page.locator('#access [name='+name+']').fill(text)
        }
        await page.locator('#submit').click()
        stage='verify code, ID token, userinfo'
        const response=await session
        assert.equal(response?.status(),200)
        const {session:reader}=await response.json()
        stage='read and deny writes'
        await page.getByText('Текст для читателя').waitFor()
        assert.equal((await publish(reader)).status,403)
        const old=await (await fetch(url,{headers:keyHeaders(reader)})).json()
        assert.equal(old.pages.length,1)
        for(const suffix of ['history','export','revisions/1']){
          assert.equal((await fetch(url+'/'+old.pages[0].id+'/'+suffix,{headers:keyHeaders(reader)})).status,404)
        }
        assert.equal((await fetch(app.url+'/api/v1/admin',{headers:keyHeaders(reader)})).status,403)
        stage='M06 drafts remain private'
        const drafts=app.url+'/api/v1/drafts'
        assert.equal((await fetch(drafts,{headers:keyHeaders(reader)})).status,403)
        assert.equal((await fetch(drafts,{method:'POST',headers:{...keyHeaders(reader),'Content-Type':'application/json'},
          body:JSON.stringify({space_id:'main',base_revision:0,stamp:old.spaces[0].stamp,title:'Закрыто',body:''})})).status,403)
        stage='M03 space and parent restrictions'
        const create=async(path,data)=>{
          const res=await fetch(app.url+'/api/v1/'+path,{method:'POST',
            headers:{...keyHeaders(),'Content-Type':'application/json'},body:JSON.stringify(data)})
          assert.equal(res.status,200)
          return res.json()
        }
        const {space_id}=await create('tree',{action:'create_space',title:'Закрыто'})
        const hidden=await create('pages',{space_id,title:'Секрет',body:'Внутренний текст',base_revision:0})
        const child=await create('pages',{parent_id:old.pages[0].id,title:'Детали',body:'## Данные\nТекст',base_revision:0})
        stage='M05 current section without revision history, editing or export'
        const section=url+'/'+child.id+'/sections/'+child.sections[0].id
        const options={headers:keyHeaders(reader)}
        assert.equal((await (await fetch(section,options)).json()).body,'## Данные\nТекст')
        assert.equal((await fetch(section+'?revision=1',options)).status,404)
        for(const [method,path,data] of [
          ['PATCH',section,{base_revision:1,body:'## Нельзя'}],
          ['POST',url+'/'+child.id+'/revisions/1/restore',{base_revision:1}]
        ]){
          assert.equal((await fetch(path,{method,headers:{...keyHeaders(reader),'Content-Type':'application/json'},
            body:JSON.stringify(data)})).status,404)
        }
        assert.equal((await fetch(url+'/'+child.id+'/export?portable=true',options)).status,404)
        const contents=async()=>await (await fetch(url,{headers:keyHeaders(reader)})).json()
        assert.equal((await contents()).pages.length,2)
        const search=async()=>await (await fetch(app.url+'/api/v1/search?q='+encodeURIComponent('Дан'),{headers:keyHeaders(reader)})).json()
        assert.equal((await search()).results[0].id,child.id)
        stage='M07 check current attachment rights'
        const work=await create('drafts',{page_id:child.id,space_id:'main',base_revision:1,stamp:old.spaces[0].stamp,title:child.title,body:child.body})
        const attachment=await (await fetch(drafts+'/'+work.id+'/files?name=example.txt',{
          method:'POST',headers:keyHeaders(),body:'Data'})).json()
        const body=child.body+'\n\n![Вложение](sharilla-file:'+attachment.id+')'
        const saved=await fetch(drafts+'/'+work.id+'?version=1',{method:'PUT',headers:{...keyHeaders(),'Content-Type':'application/json'},
          body:JSON.stringify({page_id:child.id,space_id:'main',base_revision:1,stamp:old.spaces[0].stamp,title:child.title,body})})
        assert.equal(saved.status,200)
        await create('drafts/'+work.id+'/publish',{version:2})
        const file=url+'/'+child.id+'/files/'+attachment.id
        assert.equal(await (await fetch(file,options)).text(),'Data')
        assert.equal((await fetch(file+'?revision=2',options)).status,404)
        await create('tree',{action:'policy',id:old.pages[0].id,stamp:old.spaces[0].stamp,rule:{groups:null,psina:false}})
        assert.equal((await fetch(file,options)).status,404)
        assert.deepEqual((await contents()).pages,[])
        assert.equal((await fetch(section,options)).status,404)
        assert.deepEqual(await search(),{total:0,results:[],suggestions:[]})
        for(const entry of [hidden,child,old.pages[0]]){
          assert.equal((await fetch(url+'/'+entry.id,{headers:keyHeaders(reader)})).status,404)
        }
        const current=await (await fetch(url,{headers:keyHeaders()})).json()
        await create('tree',{action:'policy',id:old.pages[0].id,stamp:current.spaces.find(s=>s.id==='main').stamp,rule:{groups:null,psina:true}})
        assert.equal((await fetch(file,options)).status,200)
        // Both explicit revoke and global logout enqueue a distinct sid.
        // Confirm each stage before proceeding, even if the worker is fast.
        async function delivered(expected){
          stage='verify '+expected+' signed logout deliveries'
          for(let i=0;;i++){
            const {rows}=await db.migrator.query(
              'SELECT q.attempts, q.ack_at IS NOT NULL AS ack, '+
              'extract(epoch FROM q.ack_at-q.created_at)*1000 AS ms '+
              'FROM psina.logout_queue q JOIN psina.oidc_grants g USING(sid) WHERE g.client_id=$1',[client_id])
            if(rows.length===expected&&rows.every(r=>r.ack)){
              assert.ok(rows.every(r=>r.attempts===1&&Number(r.ms)<3000))
              console.log('PSina confirmed %d logout(s), max %d ms',expected,Math.ceil(Math.max(...rows.map(r=>Number(r.ms)))))
              return
            }
            assert(i<35,'No logout acknowledgement')
            await new Promise(resolve=>setTimeout(resolve,100))
          }
        }
        if(web){
          stage='revoke one of two web grants'
          const second=await context.newPage()
          second.setDefaultTimeout(10000)
          await second.goto(app.url)
          const next=second.waitForResponse(r=>r.url()===app.url+'/auth/psina/finish').catch(()=>null)
          await second.getByText('Войти через PSina').click()
          stage='reauthorize via existing PSina cookie'
          const res=await next
          assert.equal(res?.status(),200)
          const another=keyHeaders((await res.json()).session)
          assert.equal((await fetch(file,{headers:another})).status,200)
          assert.equal((await fetch(app.url+'/auth/logout',{method:'POST',headers:another})).status,204)
          assert.equal((await fetch(file,{headers:another})).status,401)
          assert.equal((await fetch(file,options)).status,200)
          stage='verify one revoked grant'
          const grants=await db.migrator.query('SELECT count(*)::int AS n FROM psina.oidc_grants WHERE revoked_at IS NOT NULL')
          assert.equal(grants.rows[0].n,1)
          await delivered(1)
          assert.equal((await fetch(file,options)).status,200)
          await second.close()
        }
        stage='load PSina account before global logout'
        await page.goto(base+'/account')
        // PSina ignores clicks while the initial session request is busy.
        const logout=page.locator('main:not([aria-busy]) #logout-all')
        await logout.waitFor()
        stage='submit global logout'
        page.once('dialog',d=>d.accept())
        const [exit]=await Promise.all([
          page.waitForResponse(r=>r.url()===base+'/auth/logout-all'&&r.request().method()==='POST'),
          logout.click()
        ])
        assert.equal(exit.status(),200)
        stage='return to guest after global logout'
        await page.locator('#guest').waitFor()
        if(web)await delivered(2)
        stage='deny old URL'
        assert.equal((await fetch(file,options)).status,401)
        assert.equal((await fetch(url+'/'+old.pages[0].id,{headers:keyHeaders(reader)})).status,401)
        stage='offline owner'
        await shutdown()
        assert.equal(await (await fetch(file,{headers:keyHeaders()})).text(),'Data')
        assert.equal((await publish()).status,200)
        assert.equal((await fetch(app.url+'/auth/psina/start',{method:'POST'})).status,502)
      }finally{
        await browser?.close()
        await app.stop()
      }
    },{oidc:true})
  }catch{throw Error('PSina test failed at '+stage)}finally{process.chdir(previous)}
})
