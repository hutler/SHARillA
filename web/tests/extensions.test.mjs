import {test} from 'node:test'
import assert from 'node:assert/strict'
import {randomBytes} from 'node:crypto'
import {createServer} from 'node:http'
import {once} from 'node:events'
import {launch,keyHeaders,owner} from './service.mjs'

const secret=randomBytes(32).toString('base64url')
const manifest={id:'build',api:1,version:'1.0.0',capabilities:['article.updated','card.read']}
const pages='/api/v1/pages',ext='/api/v1/extensions'
const page={base_revision:0,title:'Тест',body:'~~~sharilla-ext-build\nrun_42\n~~~'}
export function client(app){
  return async(path,data,status=200,method=data?'POST':'GET',key=owner)=>{
    const res=await fetch(app.url+path,{method,headers:{...keyHeaders(key),'Content-Type':'application/json'},body:data?JSON.stringify(data):undefined})
    assert.equal(res.status,status,method+' '+path)
    assert.equal(res.headers.get('cache-control'),'no-store')
    if(status===404)assert.equal(await res.text(),'')
    if([200,422].includes(status))return res.json()
  }
}
test('SDK v1 · manifest, least privilege, repeated event ID, revocation during callback and disable',async()=>{
  const app=await launch(':memory:')
  const req=client(app)
  let delayed=false,release,notify
  const started=new Promise(resolve=>notify=resolve)
  const wait=new Promise(resolve=>release=resolve)
  const calls=[]
  const server=createServer(async(r,res)=>{
    assert.equal(r.headers.authorization,'Bearer '+secret)
    assert.equal(r.url,'/extension/v1')
    let body=''
    for await(const part of r)body+=part
    const frame=JSON.parse(body)
    assert.deepEqual(Object.keys(frame).sort(),['api','extension','operation','page_id','revision','subject'])
    calls.push(frame)
    if(delayed){notify();await wait}
    const {event_id}=frame.operation
    res.end(JSON.stringify(event_id?{kind:'ack',event_id}:{kind:'card',title:'OK',detail:'Test'}))
  })
  server.listen(0,'127.0.0.1')
  await once(server,'listening')
  try{
    const setup={manifest,secret,port:server.address().port}
    const {id}=await req(pages,page)
    const endpoint=ext+'/build',invoke=pages+'/'+id+'/extensions/build'
    const read={revision:1,object_id:'run_42'}
    const grants=manifest.capabilities.map(capability=>({capability,page_id:id,subject:'owner'}))
    assert.deepEqual(await req(ext,{...setup,manifest:{...manifest,api:2}},422),{error:'unsupported_api',supported_api:1})
    await req(ext,{...setup,manifest:{...manifest,capabilities:['admin']}},422)
    await req(ext,{...setup,secret:owner},400)
    await req(ext,setup,204)
    await req(invoke,read,404)
    await req(endpoint,grants,204,'PUT')
    await req(invoke,{...read,object_id:'other'},404)
    assert.equal(calls.length,0)
    assert.equal((await req(invoke,read)).title,'OK')
    assert.deepEqual(await req(invoke,{revision:1}),await req(invoke,{revision:1}))
    assert.equal(calls[1].operation.event_id,calls[2].operation.event_id)
    delayed=true
    const late=req(invoke,read,404)
    await started
    await req(endpoint,[],204,'PUT')
    release()
    await late
    await req(invoke,read,404)
    await req(endpoint,null,204,'DELETE')
    assert.equal((await req(pages+'/'+id)).body,page.body)
    await req(invoke,read,404)
    assert.equal(calls.length,4)
  }finally{release();server.close();server.closeAllConnections();await app.stop()}
})
