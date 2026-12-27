import assert from 'node:assert/strict'
import {test} from 'node:test'
import {spawnSync} from 'node:child_process'
import {tmpdir} from 'node:os'
import {join} from 'node:path'
import {mkdtemp,rm,readdir} from 'node:fs/promises'
import {randomBytes} from 'node:crypto'
import {postgres} from './postgres.mjs'
import {binary,launch,keyHeaders,owner} from './service.mjs'

const pages='/api/v1/pages',drafts='/api/v1/drafts'
const password=randomBytes(20).toString('hex')
const png=Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=','base64')

function client(app){
  async function req(path,key=owner,data=null,status=200,method=data?'POST':'GET'){
    const image=Buffer.isBuffer(data)
    const r=await fetch(app.url+path,{method,headers:{...keyHeaders(key),'Content-Type':image?'image/png':'application/json'},
      body:data?(image?data:JSON.stringify(data)):undefined})
    assert.equal(r.status,status,method+' '+path)
    assert.equal(r.headers.get('cache-control'),'no-store')
    if(status===404)assert.equal(await r.text(),'')
    if(status===200)return r.headers.get('content-type').startsWith('image/')?Buffer.from(await r.arrayBuffer()):r.json()
  }
  return {req,cmd:data=>req('/api/v1/admin',owner,data,204),
    login:async login=>(await req('/auth/local',null,{login,password})).session}
}

async function start(db,dir){
  const app=await launch(db,'--files',join(dir,'images'))
  try{
    const {req,cmd,login}=client(app)
    await cmd({action:'group',name:'QA',permission:'editor'})
    for(const user of ['alice','bob']){
      await cmd({action:'account',kind:'member',login:user,password})
      await cmd({action:'membership',login:user,team:'QA',add:true})
    }
    const a=await login('alice'),b=await login('bob')
    const stamp=(await req(pages)).spaces[0].stamp
    const data={title:'Документ',body:'Невидимый',space_id:'main',base_revision:0,stamp}
    const {id,version}=await req(drafts,a,data)
    const url=drafts+'/'+id
    assert.equal(version,1)
    assert.equal((await req(drafts,a)).length,1)
    for(const key of [owner,b]){
      assert.deepEqual(await req(drafts,key),[])
      await req(url,key,null,404)
      await req(url+'?version=1',key,data,404,'PUT')
    }
    assert.equal((await req('/api/v1/search?q='+encodeURIComponent(data.body),a)).total,0)
    assert.deepEqual((await req(pages,a)).pages,[])
    await req(url+'/images',a,Buffer.from('<svg/>'),415)
    const img=await req(url+'/images',a,png)
    const path='/images/'+img.id
    assert.deepEqual(await req(url+path,a),png)
    await req(url+path,b,null,404)
    const body='## Начало\n![Экран](sharilla-image:'+img.id+')\n\n## Конец\nНе менять'
    await req(url+'?version=1',a,{...data,body},200,'PUT')
    await req(url+'?version=1',a,data,409,'PUT')
    await req(url+'/publish',a,{version},409)
    return {url,path,body,data}
  }finally{await app.stop()}
}

async function verify(db,dir,{url,path,body,data}){
  const app=await launch(db,'--files',join(dir,'images'))
  try{
    const {req,login}=client(app)
    const a=await login('alice'),b=await login('bob')
    const restored=await req(url,a)
    assert.equal(restored.body,body)
    assert.equal(restored.version,2)
    assert.deepEqual(await req(url+path,a),png)
    const p=await req(url+'/publish',a,{version:2})
    assert.equal(p.revision,1)
    assert.equal(p.body,body)
    assert.equal((await req(drafts,a)).length,0)
    await req(url+'/publish',a,{version:2},404)
    const page=pages+'/'+p.id
    assert.deepEqual(await req(page+path,b),png)
    const other=await req(pages,b,{title:'Копия',body,base_revision:0})
    await req(pages+'/'+other.id+path,b,null,404)
    const part={...data,page_id:p.id,section_id:p.sections[0].id,base_revision:1,body:'## Изменено\nЛичное\n\n'}
    const work=drafts+'/'+(await req(drafts,a,part)).id
    assert.equal((await req(page+'/history',b)).length,1)
    await req(page,b,{title:p.title,body,base_revision:1},200,'PUT')
    await req(work+'/publish',a,{version:1},409)
    assert.equal((await req(work,a)).body,part.body)
    await req(work+'?version=1',a,{...part,base_revision:2},200,'PUT')
    const patched=await req(work+'/publish',a,{version:2})
    assert.equal(patched.body,part.body+'## Конец\nНе менять')
    await req(page+path,a,null,404)
    assert.deepEqual(await req(page+path+'?revision=1',b),png)
    const pending=drafts+'/'+(await req(drafts,a,{...part,base_revision:3})).id
    const discard=drafts+'/'+(await req(drafts,a,data)).id
    for(let i=0;i<20;i++)await req(discard+'/images',a,png)
    await req(discard+'/images',a,png,413)
    await req(discard+'?version=2',a,null,409,'DELETE')
    await req(discard+'?version=1',a,null,204,'DELETE')
    assert.equal((await readdir(join(dir,'images'))).length,1)
    await req('/api/v1/tree',owner,{action:'policy',id:p.id,stamp:data.stamp,rule:{groups:[],psina:false}})
    assert.deepEqual(await req(drafts,a),[])
    await req(pending,a,null,404)
    await req(pending+'/publish',a,{version:1},404)
    await req(page+path+'?revision=1',a,null,404)
  }finally{await app.stop()}
}

for(const pg of [false,true])test('M06 · '+(pg?'PostgreSQL migration':'SQLite restart')+' · drafts, images, stale writes and revocation',{skip:pg&&!process.env.PG_BIN},async()=>{
  const dir=await mkdtemp(join(tmpdir(),'sharilla-drafts-'))
  let server
  try{
    const file=join(dir,'content.db')
    const data=await start(file,dir)
    if(pg){
      server=await postgres(dir)
      const result=spawnSync(binary,['--migrate-to-postgres','--db',file],{
        env:{...process.env,SHARILLA_POSTGRES_URL:server.url},windowsHide:true,encoding:'utf8',timeout:30000})
      assert.equal(result.status,0,result.stderr)
    }
    await verify(server??file,dir,data)
  }finally{
    server?.stop()
    await rm(dir,{recursive:true,force:true})
  }
})
