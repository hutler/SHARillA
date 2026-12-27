import {test} from 'node:test'
import assert from 'node:assert/strict'
import {once} from 'node:events'
import {randomUUID} from 'node:crypto'
import {createServer} from 'node:net'
import {join,resolve} from 'node:path'
import {pathToFileURL} from 'node:url'
import {readFileSync,writeFileSync,mkdirSync,copyFileSync} from 'node:fs'
import {pauseBridge} from './l2-stop.mjs'
import {checkA14} from './article-link.mjs'
import {withBuild} from './smelter-lab.mjs'
import {checkSmelter,installEvidence} from './smelter-check.mjs'
import {checkL2} from './l2.mjs'
import {postgres} from './postgres.mjs'
import {chromium} from 'playwright-core'
import {request} from 'node:https'
import {execFileSync} from 'node:child_process'
import {binary,launch,keyHeaders,owner as adminKey} from './service.mjs'

async function port(){
  const s=createServer()
  s.listen(0,'127.0.0.1')
  await once(s,'listening')
  const {port}=s.address()
  await new Promise(resolve=>s.close(resolve))
  return port
}

for(const scenario of [
  ...(process.env.SMELTER_LAB?['T164 · pinned L2, real Smelter package, tracker evidence and F14 revocation']:[]),
  'T147 · real tracker mTLS, two pairs, handoff retries, pinned and live links, revocation',
  'L2 · stop and revoke during live calls, separate reviewer, persistent disable',
  'T155 · real tracker SDK, L2 proposal, human review and replay',
  'A14 · link from article, exact current task key, pinned and live, stale review and revocation'
])test(scenario,
  {skip:!process.env.POTASK_LAB,timeout:scenario.startsWith('T164')?360000:120000},async t=>{
    const sm=scenario.startsWith('T164')
    const stop=scenario.startsWith('L2')
    const l2=sm||stop||scenario.startsWith('T155')
    const lab=resolve(process.env.POTASK_LAB)
    const previous=process.argv[2]
    process.argv[2]=join(lab,'target/debug',process.platform==='win32'?'potask.exe':'potask')
    const tracker=await import(pathToFileURL(join(lab,'tests/e2e.mjs')))
    if(previous)process.argv[2]=previous
    else process.argv.length=2
    const {withProject,get,post,stopChild,cli,local,startServer}=tracker
    const exercise=async build=>withProject(async({base,p,owner,editor})=>{
      const {temp,root}=tracker
      const pairing=base+'/knowledge/pairing'
      const invite=await post(base+'/members',owner,{username:'observer',role:'viewer'})
      const viewer=await post('/auth/activate',null,{username:'observer',password:randomUUID(),code:invite.code})
      let task=await post(base+'/tasks',sm?owner:editor.token,{
        ...(sm?{type:'bug',qa_required:true,qa_profile:'logic'}:{}),title:'Release',description:'DO NOT SHARE'})
      const links=base+'/tasks/'+task.id+'/knowledge'
      let revision=task.revision
      const here=join(temp,'studio'),there=join(root,'sharilla')
      await stopChild(tracker.server)
      for(const path of [here,join(temp,'tide')])cli([...local(path),'init'])
      mkdirSync(there)
      for(const file of ['key.pem','cert.pem'])copyFileSync(join(temp,'tide',file),join(there,file))
      copyFileSync(join(there,'cert.pem'),join(here,'peer.pem'))
      copyFileSync(join(here,'cert.pem'),join(there,'peer.pem'))
      const listen='127.0.0.1:'+await port(),peer='127.0.0.1:'+await port()
      writeFileSync(join(root,'sharilla.json'),JSON.stringify({
        version:1,mode:l2?'drafts':'links',installation_id:'tide',peer_id:'studio',epoch:'one',listen:peer,
        origin:'https://'+listen,web_origin:'https://studio.invalid',projects:{[p.id]:'main'}
      }))
      const source=sm?await installEvidence({build,tracker,base,p,task,owner,here,temp,root,t}):null
      const gate=stop?await pauseBridge(t,peer):null
      writeFileSync(join(here,'bridge.json'),JSON.stringify({
        ...(sm?{smelter:{port:source.port,instance_id:'ci',project:'tide'}}:{}),
        installation_id:'studio',peer_id:'tide',project_id:p.id,space_id:'main',epoch:'one',listen,peer:gate?.address??peer,l2
      }))
      await startServer()
      if(sm){task=await source.sync();revision=task.revision}
      const db=join(temp,'knowledge.db')
      let browser,cluster
      let app=await launch(db,'--potask',here)
      const api=async(path,key,data,code=200,method=data?'POST':'GET',uuid)=>{
        const res=await fetch(app.url+path,{method,headers:{...keyHeaders(key),...(uuid?{'Idempotency-Key':uuid}:{}),'Content-Type':'application/json'},body:data?JSON.stringify(data):undefined})
        assert.equal(res.status,code,path+' '+(data?.action??''))
        assert.equal(res.headers.get('cache-control'),'no-store')
        if(code===200)return res.json()
      }
      const rpc=(key,data,status,uuid)=>api('/api/v1/potask',key,data,status,'POST',uuid)
      const admin=data=>api('/api/v1/admin',adminKey,data,204)
      const password=randomUUID()
      const login=async name=>(await api('/auth/local',null,{login:name,password})).session
      const membership=(login,add)=>admin({action:'membership',login,team:'QA',add})
      const click=async(page,name)=>page.getByRole('button',{name,exact:true}).click()
      async function signIn(login,path=''){
        const page=await browser.newPage()
        page.setDefaultTimeout(10000)
        await page.goto(app.url+path)
        await click(page,'По логину')
        await page.locator('#login').fill(login)
        await page.locator('#key').fill(password)
        await click(page,'Войти')
        return page
      }
      const wire=(extra={},identity=true,headers={})=>new Promise((resolve,reject)=>{
        const req=request({
          host:'127.0.0.1',port:Number(listen.split(':').at(-1)),agent:false,path:'/bridge/v1',method:'POST',
          ca:readFileSync(join(here,'cert.pem')),headers:{'Content-Type':'application/json',...headers},
          ...(identity?{cert:readFileSync(join(there,'cert.pem')),key:readFileSync(join(there,'key.pem'))}:{})
        },res=>{
          let body=''
          res.on('data',chunk=>body+=chunk)
          res.on('end',()=>resolve(res.statusCode===200?JSON.parse(body):res.statusCode))
        })
        req.on('error',reject)
        req.end(JSON.stringify({version:1,sender:'tide',recipient:'studio',request_id:randomUUID(),
          project_id:p.id,space_id:'main',op:'capabilities',data:{},...extra}))
      })
      const pair=async(actor,key,other)=>{
        const value=await post(pairing+'/start',actor.token,{}, {key:randomUUID()})
        if(actor===viewer){
          const page=await signIn('boris')
          await click(page,'POTaskUHA')
          await page.getByLabel('Одноразовый код из POTaskUHA').fill(value.pairing_code)
          await click(page,'Проверить аккаунты')
          await page.getByText('boris ↔ '+value.username).waitFor()
          await click(page,'Подтвердить аккаунты')
          await page.getByText('Подтвердите связь в исходном сеансе POTaskUHA.').waitFor()
          await page.close()
          const {generation}=await get(pairing,actor.token)
          await post(pairing+'/confirm',actor.token,{generation})
          return generation
        }
        const check=await rpc(key,{action:'inspect',pairing_code:value.pairing_code})
        assert.equal(check.username,value.username)
        const consent={action:'approve',confirmation:check.confirmation}
        await rpc(other,consent,404)
        const {generation}=await rpc(key,consent)
        await get(links,actor.token,{fail:'not_found'})
        await post(pairing+'/confirm',actor.token,{generation})
        return generation
      }
      try{
        browser=await chromium.launch({channel:'chrome',headless:true})
        assert.deepEqual((await wire()).data.operations,['links.list','links.resolve','links.handoff','pinned',...(l2?['drafts']:[])])
        assert.equal((await wire({version:2})).result,'unsupported_version')
        assert.equal((await wire({space_id:'other'})).result,'unavailable')
        assert.equal(await wire({result:'ok'}),400)
        assert.equal(await wire({},true,{Authorization:'Bearer forbidden'}),400)
        await assert.rejects(wire({},false))
        await api('/bridge/v1',adminKey,{},404)
        await rpc(adminKey,{action:'status'},404)
        await admin({action:'group',name:'QA',permission:'editor'})
        for(const name of ['anna','boris']){
          await admin({action:'account',kind:'member',login:name,password})
          await membership(name,true)
        }
        let a=await login('anna'),b=await login('boris')
        const doc=await api('/api/v1/pages',a,{title:'V1',body:'Private v1',base_revision:0})
        const path='/api/v1/pages/'+doc.id
        await api(path,a,{title:'V2',body:'Current',base_revision:1},200,'PUT')
        const editorGeneration=await pair(editor,a,b)
        const generation=await pair(viewer,b,a)
        assert.deepEqual((await get(links,editor.token)).items,[])
        const handoff=async(body)=>{
          const key=randomUUID()
          const call=()=>post(links+'/handoffs',editor.token,body,{revision,key})
          const result=await call()
          assert.deepEqual(await call(),result)
          assert.match(result.url,/^https:\/\/studio.invalid\/integrations\/potask\/handoffs\/[\w-]+$/)
          return result.url.split('/').at(-1)
        }
        const migrate=async()=>{
          if(!process.env.PG_BIN)return
          cluster=await postgres(temp)
          execFileSync(binary,['--migrate-to-postgres','--db',db],{
            env:{...process.env,SHARILLA_POSTGRES_URL:cluster.url},windowsHide:true})
        }
        if(scenario.startsWith('A14')){
          await checkA14({tracker,base,p,task,links,owner,editor,viewer,editorGeneration,pairing,pair,
            a,b,api,rpc,doc,path,signIn,click,membership,handoff,async restart(){
              await app.stop()
              await migrate()
              app=await launch(cluster??db,'--potask',here)
              return {a:await login('anna'),b:await login('boris')}
            }})
          return
        }
        const add=async(mode,rev)=>{
          const handoff_id=await handoff({intent:'link'})
          await rpc(b,{action:'review',handoff_id},404)
          const r=await rpc(a,{action:'review',handoff_id})
          assert.equal(r.task.task_id,task.id)
          assert.equal(Object.keys(r.task).length,7)
          assert.equal(r.task.description,undefined)
          const decision={action:'decide',handoff_id,page_id:doc.id,mode,revision:rev}
          await rpc(b,decision,404)
          if(mode==='pinned'){
            const page=await signIn('anna','/integrations/potask/handoffs/'+handoff_id)
            const form=page.getByRole('dialog')
            await form.locator('select').first().selectOption(doc.id)
            await form.getByLabel('Номер ревизии').fill(String(rev))
            await click(page,'Привязать страницу')
            await form.getByText('Страница привязана к задаче.').waitFor()
            await page.close()
          }
          const added=await rpc(a,decision)
          assert.deepEqual(await rpc(a,decision),added)
          await rpc(a,{...decision,revision:rev+1},409)
          return added
        }
        const pinned=await add('pinned',1)
        const live=await add('live',2)
        const list=async actor=>(await get(links,actor.token)).items
        const rows=await list(viewer)
        assert.equal(rows.length,2)
        assert.equal(rows.find(i=>i.mode==='pinned').title,'V1')
        const route=links+'/'+pinned.link_id+'?link_revision=1&revision=1'
        assert.equal((await get(route,viewer.token)).url,'https://studio.invalid/integrations/potask/links/'+pinned.link_id+'/1')
        const article=await signIn('boris','/integrations/potask/links/'+pinned.link_id+'/1')
        await article.locator('article').filter({hasText:'Private v1'}).waitFor()
        await article.close()
        const open={action:'open',link_id:pinned.link_id,revision:1}
        assert.equal((await rpc(b,open)).page_id,doc.id)
        await rpc(b,{...open,revision:2},404)
        await app.stop()
        if(!l2)await migrate()
        app=await launch(cluster??db,'--potask',here)
        a=await login('anna');b=await login('boris')
        assert.equal((await rpc(b,open)).revision,1)
        if(l2){
          await admin({action:'account',kind:'member',login:'maria',password})
          await membership('maria',true)
          const issuer=await login('maria')
          await pair({token:owner},issuer,a)
          if(sm)return await checkSmelter({build,source,lab,tracker,base,p,task,owner,issuer,reviewer:a,
            api,doc,path,link:await add('pinned',2),signIn,membership})
          await checkL2({lab,tracker,app,base,p,task,links,owner,editor,issuer,reviewer:a,
            api,doc,path,live,signIn,wire,membership,gate,login,async restart(){
              await app.stop()
              await migrate()
              app=await launch(cluster??db,'--potask',here)
              return {app,reviewer:await login('anna'),issuer:await login('maria')}
            }})
          return
        }
        await membership('boris',false)
        await rpc(b,open,404)
        await get(route,viewer.token,{fail:'not_found'})
        await membership('boris',true)
        const handoff_id=await handoff({intent:'unlink',link_id:pinned.link_id,link_revision:1})
        const unlink={action:'decide',handoff_id}
        assert.equal((await rpc(a,unlink)).removed,true)
        assert.equal((await rpc(a,unlink)).removed,true)
        await rpc(b,open,404)
        assert.equal((await list(editor)).length,1)
        assert.notEqual((await add('pinned',1)).link_id,pinned.link_id)
        const stale=await handoff({intent:'link'})
        await tracker.patch(base+'/tasks/'+task.id,owner,{priority:'high'},revision)
        await rpc(a,{action:'decide',handoff_id:stale,page_id:doc.id,mode:'pinned',revision:2},409)
        assert.equal((await list(editor)).length,2)
        await post(pairing+'/revoke',viewer.token,{generation})
        await rpc(b,{action:'open',link_id:live.link_id,revision:2},404)
        assert.deepEqual(await rpc(a,{action:'revoke'}),{revoked:true,notified:true})
        await get(links,editor.token,{fail:'not_found'})
        assert.equal((await api(path,a)).revision,2)
      }finally{await browser?.close();await app.stop();cluster?.stop()}
    })
    if(sm)await withBuild(exercise)
    else await exercise()
  })
