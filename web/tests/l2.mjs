import assert from 'node:assert/strict'
import {randomUUID} from 'node:crypto'
import {DatabaseSync} from 'node:sqlite'
import {join} from 'node:path'
import {pathToFileURL} from 'node:url'
import {checkStops} from './l2-stop.mjs'
import {keyHeaders,owner as adminKey} from './service.mjs'

export async function checkL2({lab,tracker,app,base,p,task,links,owner,editor,issuer,reviewer,
  api,doc,path,live,signIn,wire,membership,restart,gate,login}){
  const {createTracker,runKnowledgeAgent}=await import(pathToFileURL(join(lab,'sdk/examples/knowledge-agent/index.mjs')))
  const {post,get}=tracker
  const scopes=['task.context','assignment.list','assignment.claim','assignment.renew','assignment.submit','knowledge.attest']
  const worker=await post(base+'/agents',owner,{name:'Instructions',scopes})
  const transport=createTracker({origin:'https://'+tracker.address,ca:tracker.ca,token:worker.token})
  const send=async (key,data,op='',expected=200,uuid)=>{
    const res=await fetch(app.url+'/api/v1/l2'+(op?'/'+op:''),{
      method:'POST',headers:{...keyHeaders(key),'Content-Type':'application/json',
        ...(uuid?{'Idempotency-Key':uuid}:{})},body:JSON.stringify(data)})
    assert.equal(res.status,expected,op||data.action)
    assert.equal(res.headers.get('cache-control'),'no-store')
    if(res.ok)return res.json()
  }
  const link_id=live.link_id
  const metadata=async()=>(await get(links,editor.token)).items.find(v=>v.link_id===link_id).draft
  if(gate){
    await checkStops({gate,send,tracker,base,p,task,links,owner,editor,issuer,reviewer,login,worker,
      doc,path,link_id,api,wire,metadata,async restart(){
        const resumed=await restart()
        app=resumed.app
        return resumed
      }})
    return
  }
  // Advance only a lease in the stopped, disposable tracker fixture.
  async function expire(assignment){
    assert.equal(tracker.root,join(tracker.temp,'server'))
    await tracker.stopChild(tracker.server)
    const db=new DatabaseSync(join(tracker.root,'potask.db'))
    try{
      const changed=db.prepare("UPDATE assignments SET lease_until=unixepoch()-1 WHERE id=? AND status='running'").run(assignment)
      assert.equal(changed.changes,1)
    }finally{db.close();await tracker.startServer()}
  }
  async function checkLease(sealed){
    const job=await post(base+'/tasks/'+task.id+'/assignments',owner,{goal:'Проверить аренду',agent_id:worker.agent_id})
    const target=base+'/assignments/'+job.id
    const basis={project_id:p.id,task_id:task.id,task_revision:task.revision,assignment_id:job.id,
      agent_id:worker.agent_id,page_id:doc.id,base_revision:2,link_id,link_revision:1}
    const {token,grant_id}=await send(issuer,{action:'grant',basis,ttl:600})
    const {generation}=await post(target+'/claim',worker.token,{})
    const scope={...basis,generation}
    const {challenge_id}=await send(token,scope,'challenge',200,randomUUID())
    const {attestation}=await post(target+'/knowledge/attest',worker.token,
      {generation,challenge_id,task_revision:task.revision},{key:randomUUID()})
    const input={...scope,attestation,challenge_id,patch:'Expired'}
    if(sealed)await send(token,input,'prepare',200,randomUUID())
    await expire(job.id)
    if(!sealed)await send(token,input,'prepare',404,randomUUID())
    const again=await post(target+'/claim',worker.token,{})
    assert.equal(again.generation,generation+1)
    if(!sealed)await send(token,input,'prepare',404,randomUUID())
    await post(target+'/submit',worker.token,{generation:again.generation,result:'Другая попытка'})
    await send(reviewer,{action:'review',link_id,revision:2,assignment_id:job.id},'',404)
    assert.equal(await metadata(),undefined)
    await send(issuer,{action:'revoke',grant_id})
  }
  await checkLease(false)
  await checkLease(true)
  const other=await post(base+'/agents',owner,{name:'Another',scopes})
  async function proposal(base_revision,patch){
    const job=await post(base+'/tasks/'+task.id+'/assignments',owner,{goal:'Обновить инструкцию',agent_id:worker.agent_id})
    const basis={project_id:p.id,task_id:task.id,task_revision:task.revision,assignment_id:job.id,
      agent_id:worker.agent_id,page_id:doc.id,base_revision,link_id,link_revision:1}
    const request={action:'grant',basis,ttl:600}
    const read={page_id:doc.id,revision:base_revision}
    const review={action:'review',link_id,revision:base_revision,assignment_id:job.id}
    if(base_revision===2){
      const disabled=await send(issuer,request)
      await send(disabled.token,read,'read')
      await send(reviewer,{action:'switch',enabled:false},'',404)
      await send(adminKey,{action:'switch',enabled:false})
      assert(!(await wire()).data.operations.includes('drafts'))
      await send(disabled.token,read,'read',404)
      await send(adminKey,{action:'switch',enabled:true})
      await send(disabled.token,read,'read',404)
      const revoked=await send(issuer,request)
      await send(issuer,{action:'revoke',grant_id:revoked.grant_id})
      await send(revoked.token,read,'read',404)
    }
    const {token,grant_id,local_agent_id}=await send(issuer,request)
    assert.notEqual(local_agent_id,worker.agent_id)
    assert(local_agent_id)
    await api(path,token,undefined,401)
    await send(token,{...read,revision:1},'read',404)
    let saved,error
    const knowledge={
      read:input=>send(token,input,'read'),
      async challenge(input,key){
        const result=await send(token,input,'challenge',200,key)
        assert.deepEqual(await send(token,input,'challenge',200,key),result)
        return result
      },
      async prepare(input,key){
        if(saved){
          const retried=await send(token,input,'prepare',200,key)
          assert.deepEqual(retried,saved)
          return retried
        }
        for(const change of [{generation:99},{page_id:'other'},{agent_id:other.agent_id},{challenge_id:'other'}])
          await send(token,{...input,...change},'prepare',404,key)
        saved=await send(token,input,'prepare',200,key)
        assert.equal(saved.draft_id,grant_id)
        for(const change of [{patch:'replaced'},{attestation:'other'}])
          await send(token,{...input,...change},'prepare',409,key)
        await send(reviewer,review,'',404)
        assert.equal(await metadata(),undefined)
        throw Object.assign(new Error('Lost acknowledgement'),{code:'response_lost'})
      }
    }
    // Preserve assertion failures in the harness, never log the SDK request or credentials.
    for(const [name,fn] of Object.entries(knowledge))knowledge[name]=async(...args)=>{
      try{return await fn(...args)}catch(e){if(e.code!=='response_lost')error=e;throw e}
    }
    const options={...basis,tracker:transport,knowledge,run_id:randomUUID(),patch}
    const done=await runKnowledgeAgent(options).catch(e=>{throw error??e})
    assert.equal(done.status,'submitted')
    assert.deepEqual(await runKnowledgeAgent(options),done)
    assert.deepEqual(await metadata(),{assignment_id:job.id,status:'review',base_revision})
    await send(issuer,review,'',404)
    await send(token,review,'',401)
    const preview=await send(reviewer,review)
    assert.equal(preview.local_agent_id,local_agent_id)
    assert.deepEqual(preview.basis,basis)
    assert.equal(preview.after,patch)
    assert.equal(preview.before,(await api(path,reviewer)).body)
    const decide={action:'decide',draft_id:grant_id,digest:preview.digest,accept:true}
    const route=links+'/'+link_id+'?link_revision=1&revision='+base_revision+'&assignment_id='+job.id
    const url=new URL((await get(route,editor.token)).url)
    assert.equal(url.pathname,'/integrations/potask/links/'+link_id+'/'+base_revision+'/drafts/'+job.id)
    return {decide,review,route,url,grant_id}
  }
  const first=await proposal(2,'New instructions')
  const decide=(data,key,status=200)=>send(reviewer,data,'',status,key)
  const key=randomUUID()
  await decide({...first.decide,digest:'wrong'},key,409)
  await send(issuer,first.decide,'',404,key)
  await membership('anna',false)
  await decide(first.decide,key,404)
  await membership('anna',true)
  const accept=()=>decide(first.decide,key)
  for(const result of await Promise.all([accept(),accept()]))
    assert.deepEqual(result,{accepted:true,revision:3})
  // Replay the original receipt after a process restart and optional database migration.
  const resumed=await restart()
  app=resumed.app
  reviewer=resumed.reviewer
  issuer=resumed.issuer
  assert.deepEqual(await accept(),{accepted:true,revision:3})
  await decide({...first.decide,accept:false},key,409)
  await decide(first.decide,randomUUID(),409)
  assert.equal((await api(path,reviewer)).revision,3)
  assert.equal((await api(path,reviewer)).body,'New instructions')
  assert.equal(await metadata(),undefined)
  await get(first.route,editor.token,{fail:'not_found'})
  const rejected=await proposal(3,'Reject sample')
  const browser=await signIn('anna',rejected.url.pathname)
  const dialog=browser.getByRole('dialog',{name:'Правка агента'})
  await dialog.getByText('Reject sample').waitFor()
  await dialog.getByRole('button',{name:'Отклонить'}).click()
  await dialog.getByText('Правка отклонена.').waitFor()
  await browser.close()
  assert.equal((await api(path,reviewer)).revision,3)
  await decide(rejected.decide,randomUUID(),409)
  const cancelled=await proposal(3,'Private sample')
  const window=await signIn('anna',cancelled.url.pathname)
  const text=window.getByText('Private sample')
  await text.waitFor()
  await send(issuer,{action:'revoke',grant_id:cancelled.grant_id})
  await text.waitFor({state:'detached'})
  await window.close()
  await decide(cancelled.decide,randomUUID(),404)
  await get(cancelled.route,editor.token,{fail:'not_found'})
  const stale=await proposal(3,'Obsolete')
  await api(path,reviewer,{title:'V4',body:'Parallel',base_revision:3},200,'PUT')
  await send(reviewer,stale.review,'',404)
  await decide(stale.decide,randomUUID(),409)
  assert.equal((await api(path,reviewer)).revision,4)
  assert.equal((await api(path,reviewer)).body,'Parallel')
}
