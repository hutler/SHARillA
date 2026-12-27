import assert from 'node:assert/strict'
import {test} from 'node:test'
import {spawnSync,execFileSync} from 'node:child_process'
import {tmpdir} from 'node:os'
import {join} from 'node:path'
import {mkdtemp,rm,readdir,mkdir,cp,writeFile} from 'node:fs/promises'
import {randomBytes} from 'node:crypto'
import {chromium} from 'playwright-core'
import {postgres} from './postgres.mjs'
import {binary,launch,keyHeaders,owner} from './service.mjs'

const pages='/api/v1/pages',drafts='/api/v1/drafts'
const password=randomBytes(20).toString('hex')
const ref=id=>'![Вложение](sharilla-file:'+id+')'
function client(app){
  async function req(path,data=null,status=200,method=data?'POST':'GET',key=owner){
    const raw=Buffer.isBuffer(data)
    const result=await fetch(app.url+path,{method,headers:{...keyHeaders(key),'Content-Type':raw?'application/octet-stream':'application/json'},
      body:data?(raw?data:JSON.stringify(data)):undefined})
    assert.equal(result.status,status,method+' '+path)
    assert.equal(result.headers.get('cache-control'),'no-store')
    if(status===404)assert.equal(await result.text(),'')
    if(status===200)return result.headers.get('content-type').startsWith('application/json')?result.json():result.text()
  }
  async function begin(page){
    const stamp=(await req(pages)).spaces.find(x=>x.id==='main').stamp
    const data={title:'Протокол',body:page?.body??'',base_revision:page?.revision??0,page_id:page?.id,space_id:'main',stamp}
    const path=drafts+'/'+(await req(drafts,data)).id
    const put=async body=>{
      await req(path+'?version=1',{...data,body},200,'PUT')
      return req(path+'/publish',{version:2})
    }
    return {path,put,upload:(value,previous)=>req(path+'/files?name=file.txt'+(previous?'&previous='+previous:''),Buffer.from(value))}
  }
  return {req,begin,login:async()=>(await req('/auth/local',{login:'anna',password})).session}
}

async function fixture(fn){
  const dir=await mkdtemp(join(tmpdir(),'sharilla-files-'))
  const files=join(dir,'files'),db=join(dir,'source.db')
  let app,server
  async function stop(){await app?.stop();app=null}
  async function start(...args){await stop();app=await launch(...args);return {...client(app),app}}
  try{
    await fn({dir,files,db,start,stop,pg:async()=>server=await postgres(dir)})
  }finally{
    await stop()
    server?.stop()
    await rm(dir,{recursive:true,force:true})
  }
}

for(const pg of [false,true])test('M07 · '+(pg?'PostgreSQL':'SQLite')+' · identical data, distinct rights, versions, offline restore and damage detection',
 {skip:pg&&!process.env.PG_BIN},()=>fixture(async({dir,db,files,start,stop,pg:cluster})=>{
    const {req,begin,login}=await start(db,'--files',files)
    const cmd=data=>req('/api/v1/admin',data,204)
    await cmd({action:'account',kind:'member',login:'anna',password})
    await cmd({action:'group',name:'QA',permission:'reader'})
    await cmd({action:'membership',login:'anna',team:'QA',add:true})
    const alice=await login()
    const first=await begin()
    const a=await first.upload('first')
    const p=await first.put(ref(a.id))
    const second=await begin()
    const b=await second.upload('first')
    const q=await second.put(ref(b.id))
    const file=(page,id)=>pages+'/'+page.id+'/files/'+id
    const old=file(p,a.id),other=file(q,b.id)
    assert.notEqual(a.id,b.id)
    assert.equal((await readdir(files)).length,1)
    assert.equal(await req(old,null,200,'GET',alice),'first')
    await req(file(q,a.id),null,404)
    const stamp=(await req(pages)).spaces[0].stamp
    await req('/api/v1/tree',{action:'policy',id:p.id,stamp,rule:{groups:[],psina:false}})
    await req(old,null,404,'GET',alice)
    await req(old+'?info=true',null,404,'GET',alice)
    assert.equal(await req(other,null,200,'GET',alice),'first')
    const work=await begin(p)
    await req(work.path+'/files?previous='+b.id,Buffer.from('test'),404)
    const next=await work.upload('second',a.id)
    assert.equal(next.version,2)
    const current=file(p,next.id)
    await work.put(ref(next.id))
    await req(old,null,404)
    assert.equal(await req(old+'?revision=1'),'first')
    const spare=await begin()
    await spare.upload('first')
    await req(spare.path+'?version=1',null,204,'DELETE')
    assert.equal((await readdir(files)).length,2)
    await stop()
    const restored=join(dir,'copy'),copy=join(dir,'copy.db')
    let target=copy
    if(pg){
      target=await cluster()
      const env={...process.env,SHARILLA_POSTGRES_URL:target.url}
      execFileSync(binary,['--migrate-to-postgres','--db',db],{env,windowsHide:true})
      const {begin}=await start(target,'--files',files)
      const temp=await begin()
      await temp.upload('first')
      await stop()
      target.stop()
      const data=join(dir,'restored-cluster')
      await cp(join(dir,'data'),data,{recursive:true})
      const ctl=(...args)=>execFileSync(join(process.env.PG_BIN,process.platform==='win32'?'pg_ctl.exe':'pg_ctl'),['-D',data,...args],{stdio:'ignore',windowsHide:true,timeout:60000})
      const opts='-p '+new URL(target.url).port+' -h 127.0.0.1'+(process.platform==='win32'?'':" -k ''")
      target.stop=()=>{}
      ctl('-l',join(dir,'restore.log'),'-o',opts,'-w','start')
      target.stop=()=>ctl('-m','fast','-w','stop')
    }else await cp(db,copy)
    await cp(files,restored,{recursive:true})
    const check=()=>spawnSync(binary,[...(pg?['--postgres']:['--db',copy]),'--files',restored,'--verify-files'],{
      env:{...process.env,SHARILLA_POSTGRES_URL:target.url??'',SHARILLA_OWNER_KEY:''},windowsHide:true,encoding:'utf8',timeout:30000})
    const ok=check()
    assert.equal(ok.status,0,ok.stderr)
    const fresh=await start(target,'--files',restored)
    const reader=await fresh.login()
    assert.equal((await fresh.req(current+'?info=true')).version,2)
    assert.equal(await fresh.req(current),'second')
    assert.equal(await fresh.req(old+'?revision=1'),'first')
    await fresh.req(old+'?revision=1',null,404,'GET',reader)
    assert.equal(await fresh.req(other,null,200,'GET',reader),'first')
    await stop()
    await writeFile(join(restored,(await readdir(restored))[0]),'damaged')
    assert.equal(check().status,1)
  }))

test('M07 · size and logical quota, adapter revocation, source loss and safe disconnect',()=>fixture(async({db,dir,files,start})=>{
  const catalog=join(dir,'source'),object='private-object',grant=join(catalog,'access',object)
  for(const name of ['access','objects'])await mkdir(join(catalog,name),{recursive:true})
  await writeFile(grant,JSON.stringify({readers:['owner']}))
  const location=join(catalog,'objects',object)
  await writeFile(location,'secret')
  const {app,req,begin}=await start(db,'--files',files,'--file-limit','8','--file-quota','9','--file-catalog',catalog)
  const d=await begin()
  await req(d.path+'/files?name=..%2Fx',Buffer.from('x'),400)
  await req(d.path+'/files',Buffer.from('123456789'),413)
  const local=await d.upload('hello')
  await req(d.path+'/files',Buffer.from('hello'),413)
  await req(d.path+'/references',{object:'..'},404)
  const external=await req(d.path+'/references',{object})
  assert.equal((await readdir(files)).length,1)
  const page=await d.put('Текст\n\n'+ref(local.id)+'\n\n'+ref(external.id))
  const path=pages+'/'+page.id,remote=path+'/files/'+external.id
  assert.equal(await req(remote),'secret')
  const browser=await chromium.launch({channel:'chrome',headless:true})
  try{
    const p=await browser.newPage()
    p.setDefaultTimeout(13000)
    await p.goto(app.url+'/#/page/'+page.id)
    await p.locator('#key').fill(owner)
    const click=name=>p.getByRole('button',{name,exact:true}).click()
    await click('Войти')
    await p.locator('.files button').nth(1).click()
    await p.locator('.files pre').filter({hasText:'secret'}).waitFor()
    await writeFile(grant,JSON.stringify({readers:[]}))
    await p.locator('.files').getByText('Файл недоступен.').waitFor()
    assert.doesNotMatch(await p.locator('body').innerText(),/secret/)
    await p.locator('.files button').first().click()
    await p.locator('.files pre').filter({hasText:'hello'}).waitFor()
  }finally{await browser.close()}
  await req(remote,null,404)
  await req(remote+'?info=true',null,404)
  assert.doesNotMatch(await req(path+'/export?portable=true'),/secret|private-object/)
  await writeFile(grant,JSON.stringify({readers:['owner']}))
  await writeFile(location,'changed')
  await req(remote,null,404)
  await rm(location)
  await req(remote,null,404)
  await writeFile(location,'secret')
  const fresh=await start(db,'--files',files)
  await fresh.req(remote,null,404)
  assert.match((await fresh.req(path)).body,/Текст/)
  assert.equal(await fresh.req(path+'/files/'+local.id),'hello')
}))

// Two vector pages, no fonts, embedded scripts or network resources.
function pdf(){
  const paint='0.1 0.4 0.3 rg 20 20 80 50 re f\n'
  const objects=['<< /Type /Catalog /Pages 2 0 R >>','<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] >>',
    ...Array(2).fill('<< /Type /Page /Parent 2 0 R /MediaBox [0 0 120 90] /Resources << >> /Contents 5 0 R >>'),
    '<< /Length '+paint.length+' >>\nstream\n'+paint+'endstream']
  let text='%PDF-1.4\n',xref='xref\n0 6\n0000000000 65535 f \n'
  for(const [i,obj] of objects.entries()){
    xref+=String(text.length).padStart(10,'0')+' 00000 n \n'
    text+=(i+1)+' 0 obj\n'+obj+'\nendobj\n'
  }
  return Buffer.from(text+xref+'trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n'+text.length+'\n%%EOF\n')
}

test('M07 · PDF canvas, page navigation, version replacement and history',()=>fixture(async({db,files,start})=>{
  const {app,req}=await start(db,'--files',files)
  const browser=await chromium.launch({channel:'chrome',headless:true})
  const errors=[]
  try{
    const p=await browser.newPage()
    p.setDefaultTimeout(11000)
    p.on('pageerror',e=>errors.push(e.message))
    p.on('request',r=>{if(/^https?:/.test(r.url())&&!r.url().startsWith(app.url+'/'))errors.push('network')})
    const click=name=>p.getByRole('button',{name,exact:true}).click()
    await p.goto(app.url)
    await p.locator('#key').fill(owner)
    await click('Войти')
    await click('＋ Новая страница')
    await p.getByLabel('Название страницы').fill('Отчёт')
    const choose=async(button,file)=>{
      const picker=p.waitForEvent('filechooser')
      await click(button)
      await (await picker).setFiles(file)
    }
    await choose('Прикрепить файл',{name:'plan.pdf',mimeType:'application/pdf',buffer:pdf()})
    await click('plan.pdf')
    const canvas=p.getByLabel('Предпросмотр PDF')
    await canvas.waitFor()
    assert.ok(await canvas.evaluate(c=>c.getContext('2d').getImageData(80,80,1,1).data[0]<100))
    await click('Дальше')
    await p.getByText('Страница 2 из 2',{exact:true}).waitFor()
    await canvas.waitFor()
    await click('Сохранить')
    await p.getByText('Ревизия 1',{exact:true}).waitFor()
    await click('Редактировать')
    await click('plan.pdf')
    await choose('Новая версия файла',{name:'plan.txt',mimeType:'text/plain',buffer:Buffer.from('Новая версия')})
    await click('plan.txt')
    await p.locator('.files pre').filter({hasText:'Новая версия'}).waitFor()
    await click('Сохранить')
    await p.getByText('Ревизия 2',{exact:true}).waitFor()
    const {pages:[entry]}=await req(pages)
    assert.doesNotMatch((await req(pages+'/'+entry.id)).body,/plan\.pdf/)
    await click('plan.txt')
    await p.getByText(/Локальный файл · v2/).waitFor()
    await click('История')
    await click('v1 · Отчёт')
    await click('plan.pdf')
    await canvas.waitFor()
    assert.deepEqual(errors,[])
  }finally{await browser.close()}
}))

test('M07 · upgrade old M06 image without changing bytes or URL',()=>fixture(async({db,files,start,stop})=>{
  const {DatabaseSync}=await import('node:sqlite')
  const {begin,req}=await start(db,'--files',files)
  const d=await begin()
  const bytes=Buffer.from('89504e470d0a1a0a','hex')
  const {id}=await req(d.path+'/images',bytes)
  const page=await d.put('![Фото](sharilla-image:'+id+')')
  await stop()
  const [stored]=await readdir(files)
  const {rename}=await import('node:fs/promises')
  await rename(join(files,stored),join(files,id))
  const old=new DatabaseSync(db)
  old.exec('DROP TABLE file_versions; PRAGMA user_version=6')
  old.close()
  const {app}=await start(db,'--files',files)
  const r=await fetch(app.url+pages+'/'+page.id+'/images/'+id,{headers:keyHeaders()})
  assert.equal(r.status,200)
  assert.deepEqual(Buffer.from(await r.arrayBuffer()),bytes)
}))
