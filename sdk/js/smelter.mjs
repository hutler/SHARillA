// Operator-side adapter. The caller supplies existing, independent tracker
// and Smelter sessions. No credential, URL or local file comes from the article.
import {createServer} from 'node:https'
import {once} from 'node:events'
import {isDeepStrictEqual} from 'node:util'
import {X509Certificate} from 'node:crypto'

function requireAccess(ok){
  if(!ok)throw new Error('unavailable')
}

async function visibleFact(context,request){
  const cursors=new Set()
  let cursor=''
  for(let i=0;i<100;i++){
    const page=await context(request,cursor)
    requireAccess(page?.task_id===request.task_id&&page.revision===request.task_revision)
    const fact=page.facts.find(f=>f.id===request.smelter.evidence_id)
    if(fact){
      const s=fact.source
      requireAccess(fact.kind==='verify_in'&&s?.origin==='smelter'&&s.quality==='confirmed')
      return s
    }
    cursor=page.next_cursor
    requireAccess(page.truncated&&typeof cursor==='string'&&/^[\w-]+$/.test(cursor)&&!cursors.has(cursor))
    cursors.add(cursor)
  }
  throw new Error('unavailable')
}

export function evidenceReader({link,context,session,bindSmelterReader}){
  const pin=structuredClone(link)
  const {installation_id:installationId,project_id:projectId,local_project:localProject}=pin
  const head={channel:pin.channel.name}
  async function observe(login){
    const current=await session(login)
    const reader=bindSmelterReader({session:current,installationId,projectId,localProject})
    requireAccess((await reader.card(pin)).status==='succeeded')
    // F14 verifies the pipeline and the precise assignment, then hashes the
    // package as it streams. Do not retain bytes or create a preview file.
    const receipt=await reader.download(pin,bytes=>bytes.fill(0))
    const row=await current.run('head',head)
    requireAccess(row.event===pin.channel.assignment_id&&row.run===pin.run_id&&
      row.attempt===pin.attempt_id&&row.path===pin.artifact.path&&row.size===receipt.size&&
      row.sha256===receipt.sha256)
    return {instance_id:installationId,project:localProject,pipeline_id:pin.pipeline_id,
      run_id:row.run,attempt_id:row.attempt,path:row.path,sha256:receipt.sha256}
  }
  return async request=>{
    const ref=request.smelter.reference
    const source=await visibleFact(context,request)
    requireAccess(source.instance===installationId&&source.project===localProject&&
      source.pipeline_id===pin.pipeline_id&&source.run_id===pin.run_id&&
      source.attempt_id===pin.attempt_id&&source.package.sha256===pin.artifact.sha256&&
      (source.package.path===undefined||source.package.path===pin.artifact.path))
    const observed=await observe(request.owner)
    requireAccess(isDeepStrictEqual(observed,ref))
    if(request.reviewer!==null){
      requireAccess(request.owner!==request.reviewer)
      requireAccess(isDeepStrictEqual(await observe(request.reviewer),observed))
    }
    // The tracker can hide or replace a fact during a streamed read.
    requireAccess(isDeepStrictEqual(await visibleFact(context,request),source))
    return {allowed:true,...observed}
  }
}

export async function serveEvidence({key,cert,ca,verify}){
  const peer=new X509Certificate(ca).raw
  const server=createServer({key,cert,ca,requestCert:true,rejectUnauthorized:true},async(req,res)=>{
    res.setHeader('Cache-Control','no-store')
    try{
      requireAccess(req.socket.authorized&&peer.equals(req.socket.getPeerCertificate().raw))
      requireAccess(req.method==='POST'&&req.url==='/smelter/v1'&&!req.headers.authorization&&!req.headers.cookie)
      let data=''
      req.setEncoding('utf8')
      for await(const part of req){
        data+=part
        requireAccess(data.length<=8192)
      }
      const result=await verify(JSON.parse(data))
      res.writeHead(200,{'Content-Type':'application/json'}).end(JSON.stringify(result))
    }catch{res.writeHead(404).end()}
  })
  server.listen(0,'127.0.0.1')
  await once(server,'listening')
  return {port:server.address().port,close:()=>new Promise(resolve=>server.close(resolve))}
}
