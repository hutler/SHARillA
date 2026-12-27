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

import {chromium} from 'playwright-core'
import {spawn} from 'node:child_process'
import {tmpdir} from 'node:os'
import {mkdtemp,writeFile,readdir,rm,readFile} from 'node:fs/promises'
import {join} from 'node:path'
import {createInterface} from 'node:readline'

test('SDK v1 · independent Rust example, source denial, disconnect and durable deduplication',
  {skip:!process.env.SHARILLA_EXAMPLE},async()=>{
    const app=await launch(':memory:')
    const req=client(app)
    const dir=await mkdtemp(join(tmpdir(),'sharilla-build-card-'))
    const sample=JSON.parse(await readFile(new URL('../../examples/build-card/manifest.json',import.meta.url)))
    let browser,child
    async function start(){
      child=spawn(process.env.SHARILLA_EXAMPLE,[],{cwd:dir,windowsHide:true,stdio:['ignore','pipe','inherit'],
        env:{SystemRoot:process.env.SystemRoot,BUILD_CARD_KEY:secret}})
      const [line]=await once(createInterface({input:child.stdout}),'line')
      await req(ext,{manifest:sample,secret,port:Number(line)},204)
    }
    const stop=async()=>{if(child){const done=once(child,'exit');child.kill();await done;child=null}}
    const access=readers=>writeFile(join(dir,'grant-run_42.json'),JSON.stringify({title:'Build <img src=x>',status:'passed',readers}))
    try{
      await access(['owner'])
      await writeFile(join(dir,'grant-events.json'),JSON.stringify({readers:['owner']}))
      const {id}=await req(pages,page)
      const grants=sample.capabilities.map(capability=>({capability,page_id:id,subject:'owner'}))
      const invoke=pages+'/'+id+'/extensions/build',path=ext+'/build'
      const event=()=>req(invoke,{revision:1})
      await start()
      await req(path,grants,204,'PUT')
      const a=await event()
      assert.deepEqual(await Promise.all([event(),event()]),[a,a])
      browser=await chromium.launch({channel:'chrome',headless:true})
      const p=await browser.newPage()
      p.setDefaultTimeout(13000)
      await p.goto(app.url+'/#/page/'+id)
      await p.locator('#key').fill(owner)
      await p.getByRole('button',{name:'Войти',exact:true}).click()
      const card=p.locator('.external strong').filter({hasText:'Build <img src=x>'})
      await card.waitFor()
      assert.equal(await p.locator('.external img').count(),0)
      await access([])
      await p.locator('.external.missing').waitFor()
      assert.doesNotMatch(await p.locator('body').innerText(),/passed/)
      await req(invoke,{revision:1,object_id:'run_42'},404)
      await req(path,null,204,'DELETE')
      await stop()
      assert.equal((await req(pages+'/'+id)).body,page.body)
      await access(['owner'])
      await start()
      await req(path,grants,204,'PUT')
      await card.waitFor()
      assert.deepEqual(await event(),a)
      assert.equal((await readdir(join(dir,'inbox'))).length,1)
    }finally{
      await browser?.close()
      await stop()
      await app.stop()
      await rm(dir,{recursive:true,force:true})
    }
  })
