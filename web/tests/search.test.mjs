import assert from 'node:assert/strict'
import {test} from 'node:test'
import {Client} from 'pg'
import {once} from 'node:events'
import {connect,createServer} from 'node:net'
import {setTimeout as delay} from 'node:timers/promises'
import {spawnSync} from 'node:child_process'
import {existsSync} from 'node:fs'
import {copyFile,mkdtemp,rm} from 'node:fs/promises'
import {tmpdir} from 'node:os'
import {join} from 'node:path'
import {DatabaseSync} from 'node:sqlite'
import {randomBytes} from 'node:crypto'
import {binary,keyHeaders,launch,owner} from './service.mjs'
import {chromium} from 'playwright-core'
import {postgres,removeFixture} from './postgres.mjs'

const pages='/api/v1/pages',admin='/api/v1/admin',tree='/api/v1/tree'
const password=randomBytes(20).toString('hex')
function client(app){
  async function req(path,key=owner,data=null,status=200,method=data?'POST':'GET'){
    const r=await fetch(app.url+path,{method,headers:{...keyHeaders(key),'Content-Type':'application/json'},
      body:data?JSON.stringify(data):undefined})
    assert.equal(r.status,status,path+' '+(data?.action??method))
    assert.equal(r.headers.get('cache-control'),'no-store')
    if(status===404)assert.equal(await r.text(),'')
    if(status===200)return r.json()
  }
  return {
    req,
    command:data=>req(admin,owner,data,204),
    login:async login=>(await req('/auth/local',null,{login,password})).session,
    create:(title,body,parent_id=null,key=owner)=>req(pages,key,{title,body,parent_id,base_revision:0}),
    search:(q,key=owner,extra='')=>req('/api/v1/search?q='+encodeURIComponent(q)+extra,key)
  }
}

async function seed(file){
  const app=await launch(file)
  try{
    const {command,create,req}=client(app)
    await command({action:'account',kind:'member',login:'writer',password})
    await command({action:'account',kind:'operator',login:'ops',password})
    await command({action:'group',name:'QA',permission:'editor'})
    await command({action:'membership',login:'writer',team:'QA',add:true})
    const target=await create('Справочник','Первая редакция')
    await req(pages+'/'+target.id,owner,{base_revision:1,title:'Памятка',body:'Вторая редакция'},200,'PUT')
    const root=await create('Раздел','Открытая часть')
    const doc=await create('Руководство','Ёжик **Deployments** 🚀 [Памятка](#/page/'+target.id+')',root.id)
    await command({action:'grant',login:'ops',page:doc.id,revision:1,seconds:3600})
    return {target,root,doc}
  }finally{await app.stop()}
}

async function verify(db,{target,root,doc}){
  const app=await launch(db)
  try{
    const {req,search,login,create,command}=client(app)
    const w=await login('writer'),op=await login('ops')
    const diag=await req('/api/v1/diagnostics',op)
    assert.ok(typeof db==='object'?diag.postgres:diag.sqlite)
    assert.equal((await req(pages+'/'+target.id+'/revisions/1',w)).body,'Первая редакция')
    assert.equal((await req(pages+'/'+target.id,w)).revision,2)
    assert.equal((await search('первая',w)).total,0)
    const read=await search('еЖи DEPloY',w)
    assert.equal(read.total,1)
    assert.equal(read.results[0].id,doc.id)
    assert.match(read.results[0].snippet,/Ёжик Deployments/)
    assert.deepEqual(read.suggestions,['deployments'])
    assert.equal((await search('ЁЖИК',op)).total,1)
    assert.equal((await search('руковод',w)).total,1)
    assert.equal((await search('%%% ',w)).total,0)
    await req('/api/v1/search?q=test&limit=1000',w,null,400)
    const refs=pages+'/'+target.id+'/backlinks'
    assert.deepEqual((await req(refs,w)).map(r=>r.id),[doc.id])
    await req(refs,op,null,404)
    const other=await create('Deploy','Обычный результат',null,w)
    assert.equal((await search('deploy',w,'&limit=1')).results[0].id,other.id)
    assert.equal((await search('deploy',w,'&limit=1&offset=1')).results[0].id,doc.id)
    const stamp=async()=>(await req(pages)).spaces[0].stamp
    const restrict=async rule=>req(tree,owner,{action:'policy',id:root.id,stamp:await stamp(),rule})
    await restrict({groups:[],psina:false})
    for(const key of [w,op]){
      assert.deepEqual(await search('ёжик',key),{total:0,results:[],suggestions:[]})
      await req(pages+'/'+doc.id,key,null,404)
      await req(pages+'/'+doc.id+'/backlinks',key,null,404)
    }
    const limited=await search('deploy',w)
    assert.equal(limited.total,1)
    assert.doesNotMatch(JSON.stringify(limited),/deployments|Ёжик|Руководство/i)
    assert.deepEqual(await req(refs,w),[])
    assert.equal((await search('deploy')).total,2)
    await restrict(null)
    assert.equal((await search('deploy',w)).total,2)
    const edit={base_revision:1,title:'Изменено',body:'Новый материал'}
    await req(pages+'/'+doc.id,w,edit,200,'PUT')
    await req(pages+'/'+doc.id,w,{...edit,body:'устаревший'},409,'PUT')
    assert.equal((await search('устаревший',w)).total,0)
    assert.equal((await search('Ёжик',w)).total,0)
    assert.deepEqual(await req(refs,w),[])
    assert.equal((await search('матер',w)).results[0].revision,2)
    const archive=async archived=>req(tree,owner,{action:'archive',space_id:'main',id:root.id,archived,stamp:await stamp()})
    await archive(true)
    assert.equal((await search('матер',owner)).total,0)
    await archive(false)
    assert.equal((await search('матер',w)).total,1)
    const {space_id}=await req(tree,owner,{action:'create_space',title:'Закрытый проект'})
    const move={action:'move',id:doc.id,stamp:await stamp(),space_id,parent_id:null}
    const preview=await req(tree,owner,move)
    await req(tree,owner,{...move,confirm:preview.confirm})
    assert.equal((await search('матер',w)).total,0)
    assert.equal((await search('матер',owner)).total,1)
    await command({action:'membership',login:'writer',team:'QA',add:false})
    assert.equal((await search('матер',w)).total,0)
    assert.equal((await search('Обычный',w)).total,0)
    const {audit}=await req(admin)
    assert.ok(audit.some(e=>e.action==='grant'))
    assert.ok(audit.some(e=>e.action==='snippet'&&e.target===doc.id))
  }finally{await app.stop()}
}

test('M04 · SQLite search, backlinks, revisions, snippets and revocation',async()=>{
  const dir=await mkdtemp(join(tmpdir(),'sharilla-fts-'))
  try{
    const file=join(dir,'content.db')
    const ids=await seed(file)
    const db=new DatabaseSync(file)
    db.exec('DROP TABLE search_terms; DROP TABLE page_links; PRAGMA user_version=3')
    db.close()
    await verify(file,ids)
  }finally{await rm(dir,{recursive:true,force:true})}
})

test('M04 · PostgreSQL migration, rollback, replay protection and the same access contract',{skip:!process.env.PG_BIN},async()=>{
  const dir=await mkdtemp(join(tmpdir(),'sharilla-pg-'))
  let pg
  try{
    pg=await postgres(dir)
    const file=join(dir,'content.db')
    const ids=await seed(file)
    const bad=join(dir,'bad.db')
    await copyFile(file,bad)
    const db=new DatabaseSync(bad)
    db.exec("UPDATE pages SET body='invalid'||char(0) WHERE revision=2")
    db.close()
    const migrate=path=>spawnSync(binary,['--migrate-to-postgres','--db',path],{
      env:{...process.env,SHARILLA_POSTGRES_URL:pg.url},windowsHide:true,encoding:'utf8',timeout:30000})
    const broken=migrate(bad)
    assert.equal(broken.status,1)
    assert.match(broken.stderr,/Migration failed for pages/)
    const result=migrate(file)
    assert.equal(result.status,0,result.stderr)
    assert.match(migrate(file).stderr,/empty public schema/)
    await verify(pg,ids)
    await verify(file,ids)
  }finally{
    pg?.stop()
    await removeFixture(dir)
  }
})

test('M04 · fresh PostgreSQL, restart and unavailable server',{skip:!process.env.PG_BIN},async()=>{
  const dir=await mkdtemp(join(tmpdir(),'sharilla-pg-new-'))
  let pg,app
  try{
    pg=await postgres(dir)
    const ids=await seed(pg)
    await verify(pg,ids)
    app=await launch(pg)
    assert.equal((await client(app).search('матер')).total,1)
    await app.stop()
    app=null
    const url=pg.url
    pg.stop()
    pg=null
    const failed=spawnSync(binary,['--postgres'],{cwd:dir,env:{...process.env,SHARILLA_OWNER_KEY:owner,
      SHARILLA_POSTGRES_URL:url},stdio:'pipe',encoding:'utf8',timeout:20000,windowsHide:true})
    assert.equal(failed.status,1)
    assert.match(failed.stderr,/Cannot connect to PostgreSQL/)
    assert.equal(failed.stderr.includes(new URL(url).password),false)
    assert.equal(existsSync(join(dir,'sharilla.db')),false)
  }finally{
    await app?.stop()
    pg?.stop()
    await removeFixture(dir)
  }
})

test('M04 · PostgreSQL waits for delayed disconnect and rejects a live second owner',
  {skip:!process.env.PG_BIN,timeout:60000},async()=>{
    const dir=await mkdtemp(join(tmpdir(),'sharilla-pg-lock-'))
    let pg,monitor,old,app,forwarded
    // Keep the database side open when the first service exits. This makes
    // delayed TCP teardown reproducible without changing any production API.
    const sockets=new Set()
    const relay=createServer({allowHalfOpen:true},socket=>{
      const upstream=connect(Number(new URL(pg.url).port),'127.0.0.1')
      for(const s of [socket,upstream]){
        sockets.add(s)
        s.on('error',()=>s.destroy())
        s.on('close',()=>sockets.delete(s))
      }
      forwarded=upstream
      socket.pipe(upstream,{end:false})
      upstream.pipe(socket)
    })
    try{
      pg=await postgres(dir)
      monitor=new Client({connectionString:pg.url})
      await monitor.connect()
      const locks=async()=>(await monitor.query(
        "SELECT pid,granted FROM pg_locks WHERE locktype='advisory' AND classid=0 AND objid=738144031")).rows
      relay.listen(0,'127.0.0.1')
      await once(relay,'listening')
      const url=new URL(pg.url)
      url.port=String(relay.address().port)
      old=await launch({url:url.href})
      const page=await client(old).create('После запуска','Сохранено')
      const [holder]=await locks()
      assert(holder.granted)
      await old.stop()
      old=null
      assert.deepEqual(await locks(),[holder])

      let exited=false
      const next=launch(pg).then(service=>{app=service}).finally(()=>{exited=true})
      const wait=async()=>{
        for(let i=0;i<200&&!exited;i++){
          const queue=await locks()
          if(queue.some(row=>!row.granted))return
          await delay(10)
        }
        assert.fail('No waiting PostgreSQL session')
      }
      try{await Promise.race([next,wait()])}
      finally{forwarded.destroy();await next}
      const [successor]=await locks()
      assert(successor.granted)
      assert.notEqual(successor.pid,holder.pid)
      assert.equal((await monitor.query('SELECT 1 FROM pg_stat_activity WHERE pid=$1',[holder.pid])).rowCount,0)
      const second=spawnSync(binary,['--postgres'],{cwd:dir,env:{...process.env,
        SHARILLA_OWNER_KEY:owner,SHARILLA_POSTGRES_URL:pg.url},encoding:'utf8',timeout:10000,windowsHide:true})
      assert.equal(second.status,1)
      assert.match(second.stderr,/Another SHARillA process owns the database/)
      assert.deepEqual(await locks(),[successor])
      assert.equal((await client(app).req(pages+'/'+page.id)).body,'Сохранено')
      for(let i=0;i<3;i++){
        await app.stop()
        app=await launch(pg)
        assert.equal((await client(app).req(pages+'/'+page.id)).revision,1)
      }
    }finally{
      await old?.stop()
      await app?.stop()
      for(const socket of sockets)socket.destroy()
      relay.close()
      await monitor?.end()
      pg?.stop()
      await removeFixture(dir)
    }
  })

test('M04 · browser clears visible search, suggestions and backlinks after revocation',async()=>{
  const dir=await mkdtemp(join(tmpdir(),'sharilla-ui-'))
  let app,browser
  try{
    const file=join(dir,'content.db')
    const {root,target,doc}=await seed(file)
    app=await launch(file)
    const {req,create}=client(app)
    await create('Общая','Общая страница для всей команды')
    browser=await chromium.launch({channel:'chrome',headless:true})
    const p=await browser.newPage()
    p.setDefaultTimeout(14000)
    const errors=[]
    p.on('pageerror',e=>errors.push(e.name))
    await p.addInitScript(()=>Object.defineProperty(navigator,'clipboard',{value:{
      writeText:async text=>{window.testLink=text}
    }}))
    await p.goto(app.url+'/#/page/'+target.id)

    await p.getByText('По логину',{exact:true}).click()
    await p.locator('#login').fill('writer')
    await p.locator('#key').fill(password)
    await p.getByText('Войти',{exact:true}).click()
    await p.getByText('Скопировать Markdown-ссылку').click()
    await p.getByText('Ссылка скопирована').waitFor()
    assert.equal(await p.evaluate(()=>window.testLink),'[Памятка](#/page/'+target.id+')')
    await p.locator('.references button').click()
    await p.locator('article').getByText('Памятка').click()
    await p.locator('.references button').waitFor()
    const field=p.getByRole('searchbox')
    await field.fill('deploy')
    await p.getByRole('group',{name:'Подсказки'}).getByText('deployments').click()
    assert.equal(await field.inputValue(),'deployments')
    await p.locator('.hit').click()
    await p.getByRole('heading',{name:doc.title}).waitFor()
    await p.locator('article a').click()
    await p.locator('.references button').waitFor()
    await field.fill('несуществующий запрос')
    await field.fill('deplo')
    await p.locator('.hit span').filter({hasText:'Ёжик'}).waitFor()
    await p.getByText('Найдено · 1',{exact:true}).waitFor()
    const stamp=(await req(pages)).spaces[0].stamp
    await req(tree,owner,{action:'policy',id:root.id,rule:{groups:[],psina:false},stamp})
    await p.getByText('Найдено · 0',{exact:true}).waitFor()
    await p.getByText('Ничего не найдено').waitFor()
    assert.doesNotMatch(await p.locator('body').innerText(),/Руководство|Ёжик|deployments|Ссылаются/i)
    assert.equal(await p.locator('.hit,.suggestions button,.references button').count(),0)
    await p.getByRole('heading',{name:'Памятка'}).waitFor()
    assert.deepEqual(errors,[])
  }finally{
    await browser?.close()
    await app?.stop()
    await rm(dir,{recursive:true,force:true})
  }
})
