import assert from 'node:assert/strict'
import {randomUUID} from 'node:crypto'
import {copyFileSync,readFileSync,writeFileSync,unlinkSync} from 'node:fs'
import {join} from 'node:path'
import {pathToFileURL} from 'node:url'
import {setTimeout as delay} from 'node:timers/promises'
import {evidenceReader,serveEvidence} from '../../sdk/js/smelter.mjs'

export async function installEvidence({build,tracker,base,p,task,owner,here,temp,root,t}){
  const {post,get}=tracker
  const dir=join(temp,'reader'),card=base+'/tasks/'+task.id
  tracker.cli([...tracker.local(dir),'init'])
  copyFileSync(join(dir,'cert.pem'),join(here,'smelter.pem'))
  const roles=['owner','qa','member','planner']
  const connections=[
    {kind:'git',instance:'git',project:'client',path:'client',branch:'main',roles},
    {kind:'smelter',instance:'ci',project:'tide',path:'smelter.json',roles}
  ]
  writeFileSync(join(root,'integrations.json'),JSON.stringify({
    schema_version:1,projects:[{project_id:p.id,root:build.dir,connections}]
  }))
  let pkg,verify
  const host=await serveEvidence({key:readFileSync(join(dir,'key.pem')),cert:readFileSync(join(dir,'cert.pem')),
    ca:readFileSync(join(here,'cert.pem')),verify:input=>verify(input)})
  t.after(host.close)
  return {
    port:host.port,
    async sync(){
      await post(base+'/connections/sync',owner,{})
      for(let i=0;;i++){
        const rows=(await get(base+'/connections',owner)).items
        if(rows.length===2&&rows.every(c=>c.last_sync&&c.status==='online'))break
        assert(i<100,'Incomplete Smelter import: '+rows.map(r=>r.status))
        await delay(100)
      }
      const change=(await get(base+'/changes',owner)).items.find(c=>c.source.oid===build.item.sources[0].oid)
      assert(change)
      const version=async()=>({revision:(await get(card,owner)).revision})
      await post(card+'/evidence',owner,{change_id:change.id,role:'fix'},await version())
      pkg=(await get(card+'/evidence',owner)).packages.find(b=>b.external_id===build.item.id)
      assert.equal(pkg?.quality,'confirmed')
      await post(card+'/qa/select',owner,{candidate_id:pkg.id},await version())
      unlinkSync(join(build.dir,build.item.package.file))
      return get(card,owner)
    },
    async bind(worker,job,transport){
      const read=cursor=>transport({method:'GET',path:'/api/v1'+card+'/context'+(cursor?'?cursor='+encodeURIComponent(cursor):'')})
      const fact=(await read()).facts.find(f=>f.kind==='verify_in'&&f.source.id===pkg.id)
      assert(fact)
      verify=evidenceReader({...build,context:async(req,cursor)=>{
        assert(req.owner==='maria'&&(req.reviewer===null||req.reviewer==='anna'))
        assert(req.project_id===p.id&&req.task_id===task.id&&req.agent_id===worker.agent_id&&req.assignment_id===job.id)
        return read(cursor)
      }})
      return fact.id
    }
  }
}

export async function checkSmelter({build,source,lab,tracker,base,p,task,owner,issuer,reviewer,
  api,doc,path,link,signIn,membership}){
  const {createTracker,runKnowledgeAgent}=await import(pathToFileURL(join(lab,'sdk/examples/knowledge-agent/index.mjs')))
  const {post}=tracker
  const scopes=['task.context','task.evidence','qa.get','assignment.list','assignment.claim',
    'assignment.renew','assignment.submit','knowledge.attest']
  const worker=await post(base+'/agents',owner,{name:'Instructions',scopes})
  const transport=createTracker({origin:'https://'+tracker.address,ca:tracker.ca,token:worker.token})
  const job=await post(base+'/tasks/'+task.id+'/assignments',owner,{goal:'Update guide',agent_id:worker.agent_id})
  const evidence_id=await source.bind(worker,job,transport)
  const {ref}=build,{link_id}=link
  const basis={project_id:p.id,task_id:task.id,task_revision:task.revision,assignment_id:job.id,
    agent_id:worker.agent_id,page_id:doc.id,base_revision:2,link_id,link_revision:1}
  const send=(user,data,op='',code=200,key)=>api('/api/v1/l2'+(op?'/'+op:''),user,data,code,'POST',key)
  const grant=(reference,id=evidence_id)=>({action:'grant',basis,ttl:900,smelter:{evidence_id:id,reference}})
  const {token,grant_id}=await send(issuer,grant(ref))
  await send(issuer,grant(ref,'wrong'),'',404)
  for(const delta of [{instance_id:'other'},{project:'other'},{pipeline_id:'other'},{run_id:'other'},
    {attempt_id:'other'},{path:'other.zip'},{sha256:'0'.repeat(64)}]){
    await send(issuer,grant({...ref,...delta}),'',404)
    await send(token,{...ref,...delta},'smelter',404)
  }
  await send(token,{...ref,evidence_id},'smelter',404)
  const patch='Install the verified package'
  const knowledge={
    read:input=>send(token,input,'read'),
    challenge:(input,key)=>send(token,input,'challenge',200,key),
    async smelter(input){
      assert.deepEqual(input,ref)
      const result=await send(token,input,'smelter')
      assert.deepEqual(result,{...ref,allowed:true})
      return result
    },
    async prepare(input,key){
      assert.deepEqual(input.smelter,ref)
      for(const smelter of [undefined,{...ref,path:'other.zip'}])
        await send(token,{...input,smelter},'prepare',404,key)
      return send(token,input,'prepare',200,key)
    }
  }
  let failure
  for(const [name,fn] of Object.entries(knowledge))knowledge[name]=async(...args)=>{
    try{return await fn(...args)}catch(e){failure=e;throw e}
  }
  const done=await runKnowledgeAgent({...basis,tracker:transport,knowledge,run_id:randomUUID(),
    patch,smelter:{...ref,evidence_id}}).catch(e=>{throw failure??e})
  assert.equal(done.status,'submitted')
  const review={action:'review',link_id,revision:2,assignment_id:job.id}
  await send(issuer,review,'',404)
  const preview=await send(reviewer,review)
  assert.deepEqual(preview.smelter,ref)
  assert.equal(preview.after,patch)
  const decide={action:'decide',draft_id:grant_id,digest:preview.digest,accept:true}
  const key=randomUUID()
  const accept=(code=200)=>send(reviewer,decide,'',code,key)
  const browser=await signIn('anna','/integrations/potask/links/'+link_id+'/2/drafts/'+job.id)
  const text=browser.getByText(patch)
  await text.waitFor()
  await browser.getByText(ref.sha256).waitFor()
  await build.revoke()
  await text.waitFor({state:'detached',timeout:16000})
  assert.equal(await browser.getByText(ref.sha256).count(),0)
  await browser.close()
  await send(token,ref,'smelter',404)
  await send(reviewer,review,'',404)
  await accept(404)
  assert.equal((await api(path,reviewer)).revision,2)
  await build.restore()
  assert.deepEqual((await send(reviewer,review)).smelter,ref)
  await membership('maria',false)
  await send(token,ref,'smelter',404)
  await accept(404)
  await membership('maria',true)
  await membership('anna',false)
  await accept(404)
  await membership('anna',true)
  for(const result of [await accept(),await accept()])assert.deepEqual(result,{accepted:true,revision:3})
  await build.disable()
  await accept(404)
  const published=await api(path,reviewer)
  assert.equal(published.revision,3)
  assert.equal(published.body,patch)
}
