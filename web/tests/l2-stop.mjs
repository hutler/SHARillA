import assert from 'node:assert/strict'
import {once} from 'node:events'
import {createServer,connect} from 'node:net'
import {randomUUID} from 'node:crypto'
import {owner as adminKey} from './service.mjs'

// The bridge makes one capabilities connection, then a separate operation.
// Hold the latter before forwarding any bytes. TLS stays end to end.
export async function pauseBridge(t,peer){
  const host='127.0.0.1',port=Number(peer.split(':')[1])
  let pending
  const sockets=new Set()
  const server=createServer({pauseOnConnect:true},client=>{
    sockets.add(client)
    client.on('close',()=>sockets.delete(client))
    client.on('error',()=>client.destroy())
    function forward(){
      const upstream=connect({host,port})
      upstream.on('error',()=>client.destroy())
      client.on('close',()=>upstream.destroy())
      client.pipe(upstream).pipe(client)
    }
    if(pending&&++pending.count===2)pending.release(forward)
    else forward()
  })
  server.listen(0,host)
  await once(server,'listening')
  t.after(()=>{
    server.close()
    for(const socket of sockets)socket.destroy()
  })
  return {
    address:host+':'+server.address().port,
    async during(request,interrupt){
      assert(!pending)
      const held=new Promise(resolve=>{pending={count:0,release:resolve}})
      const result=request()
      try{
        const forward=await Promise.race([held,result.then(()=>assert.fail('Expected a pending bridge call'))])
        try{await interrupt()}finally{forward()}
      }finally{
        pending=undefined
        await result
      }
    }
  }
}

export async function checkStops({gate,send,tracker,base,p,task,links,owner,editor,issuer,reviewer,
  login,worker,doc,path,link_id,api,wire,metadata,restart}){
  const {post,get}=tracker
  const toggle=enabled=>send(adminKey,{action:'switch',enabled})
  const cycle=async()=>{await toggle(false);await toggle(true)}
  const read={page_id:doc.id,revision:2}
  const job=async()=>{
    const {id}=await post(base+'/tasks/'+task.id+'/assignments',owner,
      {goal:'Проверить отзыв',agent_id:worker.agent_id})
    const basis={project_id:p.id,task_id:task.id,task_revision:task.revision,assignment_id:id,
      agent_id:worker.agent_id,page_id:doc.id,base_revision:2,link_id,link_revision:1}
    return {action:'grant',basis,ttl:600}
  }
  const grant=await job()
  await gate.during(()=>send(issuer,grant,'',404),cycle)
  const actions=async()=>(await api('/api/v1/admin',adminKey)).audit.map(e=>e.action)
  assert(!(await actions()).includes('l2.grant'))
  const revoke=grant_id=>send(issuer,{action:'revoke',grant_id})
  const disabled=await send(issuer,grant)
  await gate.during(()=>send(disabled.token,read,'read',404),()=>revoke(disabled.grant_id))
  await send(disabled.token,read,'read',404)

  // A real running lease and proof, with one interruption at a time.
  async function attempt(stopAt){
    const request=await job()
    const {basis}=request
    const {token,grant_id}=await send(issuer,request)
    assert.equal((await send(token,read,'read')).body,'Current')
    const target=base+'/assignments/'+basis.assignment_id
    const {generation}=await post(target+'/claim',worker.token,{})
    const scope={...basis,generation}
    const challengeKey=randomUUID()
    if(stopAt==='challenge'){
      const challenge=()=>send(token,scope,'challenge',404,challengeKey)
      await gate.during(challenge,cycle)
      await challenge()
      await send(token,read,'read',404)
      await post(target+'/cancel',owner,{reason:'Остановлено'})
      return
    }
    const {challenge_id}=await send(token,scope,'challenge',200,challengeKey)
    const {attestation}=await post(target+'/knowledge/attest',worker.token,
      {generation,challenge_id,task_revision:task.revision},{key:randomUUID()})
    const input={...scope,challenge_id,attestation,patch:'Do not publish'}
    const key=randomUUID()
    const prepare=status=>send(token,input,'prepare',status,key)
    if(stopAt==='prepare'){
      await gate.during(()=>prepare(404),()=>revoke(grant_id))
      await prepare(404)
      assert(!(await actions()).includes('l2.prepare'))
      await post(target+'/cancel',owner,{reason:'Отозвано'})
      return
    }
    const {draft_id}=await prepare(200)
    await post(target+'/submit',worker.token,{generation,result:'На рассмотрение'})
    assert.equal((await metadata()).assignment_id,basis.assignment_id)
    const review={action:'review',link_id,revision:2,assignment_id:basis.assignment_id}
    if(stopAt==='review'){
      await gate.during(()=>send(reviewer,review,'',404),()=>revoke(grant_id))
      await send(reviewer,review,'',404)
      assert.equal(await metadata(),undefined)
      return
    }
    const {digest}=await send(reviewer,review)
    const decision={action:'decide',draft_id,digest,accept:true}
    const uuid=randomUUID()
    const secondSession=await login('maria')
    for(const [actor,code] of [[token,401],[issuer,404],[secondSession,404],[adminKey,404]]){
      await send(actor,review,'',code)
      for(const accept of [false,true])await send(actor,{...decision,accept},'',code,uuid)
    }
    const decide=()=>send(reviewer,decision,'',404,uuid)
    await gate.during(decide,stopAt==='revoke'?()=>revoke(grant_id):()=>toggle(false))
    await decide()
    assert.equal((await api(path,reviewer)).revision,2)
    assert(!(await actions()).some(action=>['l2.reject','l2.accept'].includes(action)))
    return {token,review,decide}
  }
  await attempt('challenge')
  await attempt('prepare')
  await attempt('review')
  await attempt('revoke')
  const sibling=await send(issuer,grant)
  const stopped=await attempt('switch')
  async function checkOff(){
    assert(!(await wire()).data.operations.includes('drafts'))
    await send(issuer,grant,'',404)
    await send(stopped.token,read,'read',404)
    await send(sibling.token,read,'read',404)
    await send(reviewer,stopped.review,'',404)
    await stopped.decide()
    const human=await login('anna')
    assert.equal((await api(path,human)).body,'Current')
    assert.equal((await get(links,editor.token)).items.length,2)
  }
  await checkOff()
  const resumed=await restart()
  reviewer=resumed.reviewer
  issuer=resumed.issuer
  await checkOff()
  await send(reviewer,{action:'switch',enabled:true},'',404)
  await toggle(true)
  assert((await wire()).data.operations.includes('drafts'))
  await send(stopped.token,read,'read',404)
  await send(sibling.token,read,'read',404)
  await send(reviewer,stopped.review,'',404)
  await stopped.decide()
  assert.equal(await metadata(),undefined)
  const fresh=await send(issuer,grant)
  assert.equal((await send(fresh.token,read,'read')).body,'Current')
  assert.equal((await api(path,reviewer)).revision,2)
  assert(!(await actions()).some(action=>['l2.reject','l2.accept'].includes(action)))
}
