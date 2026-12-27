import {test} from 'node:test'
import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import {execFileSync,spawn} from 'node:child_process'
import {once} from 'node:events'
import {mkdtempSync,mkdirSync,readFileSync,writeFileSync,rmSync} from 'node:fs'
import {createServer} from 'node:net'
import {tmpdir} from 'node:os'
import {join,resolve} from 'node:path'
import {setTimeout as delay} from 'node:timers/promises'
import {pathToFileURL} from 'node:url'
import {nativeIssue,pinnedRevision,projectSummary} from '../../sdk/js/related.mjs'

const hidden={allowed:false}
const yes=()=>true
const issue={instance_id:'crash',project:'tide',issue_id:'demo'}
const pin={installation_id:'source',depot:'game',depot_id:17,revision:2,
  branch:'main',path:'docs/a.txt',object_id:'a'.repeat(64)}

test('Lode T249 · pinned human response, no fallback on missing or stale coordinates',async()=>{
  let row={...pin,size:8,prefix_base64:'PRIVATE'}
  const view=pinnedRevision({pin,authorize:yes,readRevision:async()=>row})
  const safe={allowed:true,path:pin.path,revision:2,size:8,object_id:pin.object_id}
  for(const delta of [{depot_id:18},{depot_id:undefined},{depot_id:'17'},{installation_id:'other'},
    {depot:'other'},{revision:3},{branch:'other'},{path:'b.txt'},{object_id:'b'.repeat(64)}]){
    assert.deepEqual(await view.refresh(),safe)
    const original=row
    row={...row,...delta}
    assert.deepEqual(await view.refresh(),hidden)
    assert.deepEqual(view.current,hidden)
    row=original
  }
  for(const delta of [{depot_id:2**53},{revision:0},{path:'../a'},{branch:'../main'},{object_id:''}]){
    let called=false
    const invalid=pinnedRevision({pin:{...pin,...delta},authorize:yes,readRevision:()=>{called=true}})
    assert.deepEqual(await invalid.refresh(),hidden)
    assert(!called)
  }
  view.close()
  assert.deepEqual(await view.refresh(),hidden)
})

test('Shnir · summary.read returns closed severity counts only, stale responses cannot restore a revoked preview',async()=>{
  let visible=true,permitted=true,wait
  const calls=[]
  const card=projectSummary({authorize:()=>visible,session:{async run(op,args){
    calls.push([op,args])
    if(!permitted)throw Error('denied')
    if(wait)await wait
    return {items:[{severity:'fatal',count:2,event_id:'sensitive',dump:'private'}],url:'private'}
  }}})
  const safe={allowed:true,items:[{severity:'fatal',count:2}]}
  assert.deepEqual(await card.refresh(),safe)
  const pending=Promise.withResolvers()
  wait=pending.promise
  const old=card.refresh()
  await delay(0)
  assert.deepEqual(card.current,hidden)
  permitted=false
  assert.deepEqual(await card.refresh(),hidden)
  pending.resolve()
  assert.deepEqual(await old,hidden)
  assert.deepEqual(card.current,hidden)
  permitted=true
  assert.deepEqual(await card.refresh(),safe)
  visible=false
  assert.deepEqual(await card.refresh(),hidden)
  assert.deepEqual(calls,Array(4).fill(['summary',{}]))
  visible=true
  for(const items of [[{severity:'private',count:1}],[{severity:'error',count:'1'}],
    [{severity:'fatal',count:1},{severity:'fatal',count:2}]]){
    const invalid=projectSummary({authorize:yes,session:{run:async()=>({items})}})
    assert.deepEqual(await invalid.refresh(),hidden)
  }
})

test('Shnir · real native reader, synthetic minidump denied, one credential revoked',{
  skip:!process.env.SHNIR_LAB,timeout:60000
},async()=>{
  const lab=resolve(process.env.SHNIR_LAB)
  const sdk=process.env.POTASK_SDK&&resolve(process.env.POTASK_SDK)
  const cwd=process.cwd(),dir=mkdtempSync(join(tmpdir(),'sharilla-shnir-'))
  let h
  try{
    mkdirSync(join(dir,'target'))
    process.chdir(dir)
    h=await import(pathToFileURL(join(lab,'tests/live.mjs')))
    h.init()
    await h.start()
    const {cli,api,P,keyfile,tokens}=h
    cli('admin','projects','create','tide','Tide')
    for(const [name,role] of [['anna','reader'],['boris','reader'],['sender','ingest']]){
      cli('admin','token','issue','tide',name,role,'--out',keyfile(name))
      tokens[name]=readFileSync(keyfile(name),'utf8')
    }
    const payload=Buffer.from('MDMP')
    const event={schema_version:1,event_id:'qa',occurred_at:new Date().toISOString(),kind:'crash',
      severity:'fatal',environment:'qa',exception:{type:'PrivateException',message:'PRIVATE'},
      attachments:[{kind:'minidump',file_id:'dump',size:payload.length,sha256:createHash('sha256').update(payload).digest('hex')}]}
    await api('sender',P+'/events','POST',event,202)
    const raw=P+'/events/qa/attachments/dump'
    await api('sender',raw,'PUT',payload,201)
    const row=await h.until(async()=>(await api('anna',P+'/issues')).items[0])
    const target={...issue,issue_id:row.issue_id}
    const connect=actor=>nativeIssue({pin:target,actor,authorize:yes,get:path=>{
      assert(/^\/api\/v1\/(access|projects\/tide\/issues)$/.test(path))
      return api(actor,path.slice(7))
    }})
    const a=connect('anna'),b=connect('boris')
    const visible={allowed:true,count:1,status:row.status}
    for(const person of [a,b])assert.deepEqual(await person.card.refresh(),visible)
    for(const name of ['anna','boris'])await api(name,raw,'GET',null,403)
    assert.deepEqual(await a.shnir({...target,project:'other'}),hidden)
    assert.deepEqual(a.card.current,hidden)
    assert.deepEqual(await a.card.refresh(),visible)
    const refs=sdk&&(await import(pathToFileURL(join(sdk,'sdk/examples/knowledge-agent/sources.mjs')))).sources
    if(refs)assert.deepEqual(await refs({knowledge:a,shnir:target}),{shnir:target})
    cli('admin','token','revoke','tide','anna')
    assert.deepEqual(await a.card.refresh(),hidden)
    assert.deepEqual(a.card.current,hidden)
    if(refs)assert.deepEqual(await refs({knowledge:a,shnir:target}),{})
    assert.deepEqual(await b.card.refresh(),visible)
    await h.stop(h.srv)
    assert.deepEqual(await b.card.refresh(),hidden)
    await h.start()
    assert.deepEqual(await b.card.refresh(),visible)
    assert.deepEqual(await a.card.refresh(),hidden)
  }finally{
    process.chdir(cwd)
    if(h)await h.stop(h.srv)
    rmSync(dir,{recursive:true,force:true,maxRetries:5})
  }
})

test('Lode · native file ACL at an old revision, path denial isolated to one reader',{
  skip:!process.env.LODE_BIN,timeout:60000
},async()=>{
  const bin=resolve(process.env.LODE_BIN),dir=mkdtempSync(join(tmpdir(),'sharilla-lode-'))
  let server
  try{
    const writer=join(dir,'writer'),storage=join(dir,'server'),config=join(storage,'loded.toml')
    mkdirSync(writer)
    const port=createServer().listen(0,'127.0.0.1')
    await once(port,'listening')
    const host='127.0.0.1:'+port.address().port
    await new Promise(resolve=>port.close(resolve))
    const origin='http://'+host
    const env={...process.env,LODE_CONFIG_DIR:join(dir,'client'),LODE_TOKEN_FILE:join(dir,'local.token'),LODE_SERVER:origin}
    delete env.LODE_TOKEN
    const file=name=>join(bin,name+(process.platform==='win32'?'.exe':''))
    const opts={env,cwd:writer,windowsHide:true,stdio:['pipe','pipe','pipe'],encoding:'utf8',timeout:10000}
    const secret=execFileSync(file('loded'),['init',storage],opts).trim().split(/\r?\n/).at(-1)
    writeFileSync(env.LODE_TOKEN_FILE,secret,{flag:'wx',mode:0o600})
    writeFileSync(config,'listen = "'+host+'"\ndata_dir = "."\n')
    server=spawn(file('loded'),['serve','--config',config],{...opts,timeout:0,stdio:'ignore'})
    await once(server,'spawn')
    const cli=(...args)=>JSON.parse(execFileSync(file('lode'),['--json',...args],opts))
    for(let i=0;;i++){
      try{cli('whoami');break}catch{assert(i<60,'Lode did not start');await delay(100)}
    }
    const a=join(writer,'a.txt')
    writeFileSync(a,'Version one')
    writeFileSync(join(writer,'b.txt'),'Independent path')
    cli('init',origin+'/game','-m','Initial')
    const revision=cli('log','--depot','game','--branch','main','-n','1').revisions[0].rev
    writeFileSync(a,'Version two')
    cli('commit','-m','Next revision')
    const actor=name=>cli('admin','agent','create',name,'--owner','admin',
      '--grant','game=read','--with-token','--scope','read').token.token
    const first=actor('alice'),second=actor('bob')
    const read=async(token,path='a.txt')=>{
      const response=await fetch(origin+'/api/v1/depots/game/files?'+new URLSearchParams({rev:revision,path}),
        {headers:{Authorization:'Bearer '+token},redirect:'error',cache:'no-store',signal:AbortSignal.timeout(3000)})
      const bytes=new Uint8Array(await response.arrayBuffer())
      try{
        if(response.status===403||response.status===404)return hidden
        assert.equal(response.status,200)
        if(path==='a.txt')assert.equal(new TextDecoder().decode(bytes),'Version one')
        const id=response.headers.get('x-lode-id')
        assert.match(id,/^[a-f0-9]{64}$/)
        return {allowed:true,revision,path,object_id:id,size:bytes.length}
      }finally{bytes.fill(0)}
    }
    const warm=await read(first)
    assert(warm.allowed)
    assert.deepEqual(await read(second),warm)
    // Native /files cannot attest the active depot ID. Never upgrade its
    // response to a T249 result even with the right file hash and ACL.
    const preview=pinnedRevision({authorize:yes,pin:{...pin,revision,path:warm.path,object_id:warm.object_id},
      readRevision:()=>read(first)})
    assert.deepEqual(await preview.refresh(),hidden)
    const rule=cli('admin','acl','add','deny','read','user:alice','--depot','game','--branch','main','--path','a.txt')
    assert.deepEqual(await read(first),hidden)
    assert.deepEqual(await read(first),hidden)
    assert((await read(first,'b.txt')).allowed)
    assert.deepEqual(await read(second),warm)
    cli('admin','acl','remove',String(rule.id))
    assert.deepEqual(await read(first),warm)
  }finally{
    if(server?.pid&&server.exitCode===null&&!server.signalCode){
      const ended=once(server,'exit')
      server.kill()
      await ended
    }
    rmSync(dir,{recursive:true,force:true,maxRetries:5})
  }
})

test('Shnir · real suite bridge with a disposable summary assignment only',{
  skip:!process.env.SHNIR_LAB
},async()=>{
  const {bridge,scopes}=await import(pathToFileURL(join(resolve(process.env.SHNIR_LAB),'suite/bridge.mjs')))
  const installation='crash',project='tide',actor='anna',subject='one',clientId='shnir'
  const [summary]=scopes(project)
  let calls=0
  const product=bridge({installation,project,async call(op){
    if(op==='resume')return {mode:'pilot',actor}
    if(op==='sign-in')return {actor,source:'psina',session:'test'}
    calls++
    assert.equal(op,'summary')
    return {items:[{severity:'error',count:3}]}
  }})
  await product.resume(actor,subject)
  const grant={...summary,principal_id:subject,local_id:actor,local_project:project,project_id:project,
    request_id:'sample',version:1,expires_at:new Date(Date.now()+90000).toISOString()}
  let assignments=[grant]
  const site={installation,subject,project,clientId,local_id:actor,local_project:project,
    client:{state:()=>({mode:'pilot',assignments})},check:async(_,t)=>t.operation==='summary.read',
    rp:{userinfo:async()=>({sub:subject})}}
  const sign=()=>product.signIn(site,{accessToken:'fixture',
    claims:{azp:clientId,sub:subject,exp:Math.floor(Date.now()/1000)+90}})
  const session=await sign()
  const card=projectSummary({session,authorize:yes})
  const safe={allowed:true,items:[{severity:'error',count:3}]}
  assert.deepEqual(await card.refresh(),safe)
  for(const [op,data] of [['detail',{issue:'a'.repeat(32)}],['dump',{event:'qa',file:'dump'}]])
    await assert.rejects(session.run(op,data))
  assert.equal(calls,1)
  assignments=[]
  assert.deepEqual(await card.refresh(),hidden)
  assert.deepEqual(card.current,hidden)
  assignments=[{...grant,version:2}]
  assert.deepEqual(await card.refresh(),hidden)
  assert.deepEqual(await projectSummary({session:await sign(),authorize:yes}).refresh(),safe)
  assert.equal(calls,2)
})

test('Lode · PSina registration binds the complete selection to a human revision object',{
  skip:!process.env.PSINA_LAB
},async()=>{
  const {scope}=await import(pathToFileURL(join(resolve(process.env.PSINA_LAB),'adapters/lode/work.mjs')))
  let calls=0,permitted=true
  const adapter={read:async(token,target,selection)=>{
    calls++
    assert.equal(token,'fixture')
    assert.deepEqual(target,{object_type:'revision',object_id:'rev2',operation:'revision.read'})
    assert.deepEqual(selection,pin)
    if(!permitted)throw Error('denied')
    return {...pin,size:5,prefix_base64:'aGVsbG8='}
  }}
  const objects=new Map([['rev2',pin]])
  const work=scope({adapter,installation:pin.installation_id,project:'tide',objects,executors:new Map()})
  const readRevision=()=>work.read('fixture','rev2',pin)
  const card=pinnedRevision({pin,authorize:yes,readRevision})
  assert.equal((await card.refresh()).allowed,true)
  await assert.rejects(work.read('fixture','rev2',{...pin,depot_id:18}))
  await assert.rejects(work.read('fixture','rev2',{...pin,path:pin.path+'/other'}))
  assert.equal(calls,1)
  permitted=false
  assert.deepEqual(await card.refresh(),hidden)
  assert.deepEqual(card.current,hidden)
  assert.equal(calls,2)
})
