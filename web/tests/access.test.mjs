import assert from 'node:assert/strict'
import {test} from 'node:test'
import {setTimeout as wait} from 'node:timers/promises'
import {mkdtemp,rm} from 'node:fs/promises'
import {tmpdir} from 'node:os'
import {join} from 'node:path'
import {DatabaseSync} from 'node:sqlite'
import {randomBytes} from 'node:crypto'
import {keyHeaders,launch,owner} from './service.mjs'

const password=()=>randomBytes(24).toString('base64url')
const api='/api/v1', pages=api+'/pages', admin=api+'/admin'

test('M02 · migrate M01, authenticate, grant, expire, revoke, block, restart',async()=>{
  const dir=await mkdtemp(join(tmpdir(),'sharilla-access-'))
  const file=join(dir,'local.db')
  let app
  try{
    const old=new DatabaseSync(file)
    old.exec("CREATE TABLE pages (id TEXT NOT NULL, revision INTEGER NOT NULL,title TEXT NOT NULL,body TEXT NOT NULL,PRIMARY KEY(id,revision)); INSERT INTO pages VALUES ('hidden',1,'Тайна','PRIVATE-1'),('hidden',2,'Закрыто','PRIVATE-2'),('one',1,'Документ','BODY')")
    old.close()
    app=await launch(file)
    const request=(path,key,data,method=data?'POST':'GET')=>fetch(app.url+path,{
      method,headers:{...(key?keyHeaders(key):{}),...(data?{'Content-Type':'application/json'}:{})},
      body:data?JSON.stringify(data):undefined})
    async function read(path,key){
      const res=await request(path,key)
      assert.equal(res.status,200,path)
      assert.equal(res.headers.get('cache-control'),'no-store')
      return res.json()
    }
    const change=async(data,status=204,key=owner)=>{
      const r=await request(admin,key,data)
      assert.equal(r.status,status,data.action)
    }
    async function auth(login,password,status=200){
      const r=await request('/auth/local',null,{login,password})
      assert.equal(r.status,status)
      if(status===200)return (await r.json()).session
    }
    const opPass=password(),memberPass=password()
    await change({action:'account',kind:'operator',login:'ops',password:opPass})
    await change({action:'account',kind:'member',login:'reader',password:memberPass})
    await change({action:'account',kind:'member',login:'OPS',password:memberPass},409)
    await change({action:'account',kind:'member',login:'bad',password:'short'},400)
    await auth('ops',memberPass,401)
    await auth('unknown',opPass,401)
    const op=await auth('ops',opPass),member=await auth('reader',memberPass)
    const restricted=async(key,id)=>{
      for(const path of ['', '/history','/revisions/1','/export']){
        const r=await request(pages+'/'+id+path,key)
        assert.equal(r.status,404,path)
        assert.equal(await r.text(),'')
      }
    }
    await restricted(op,'hidden')
    await restricted(member,'hidden')
    assert.deepEqual((await read(pages+'?q='+encodeURIComponent('Закрыто'),op)).pages,[])
    assert.equal((await request(admin,op)).status,403)
    assert.equal((await request(api+'/diagnostics',member)).status,403)
    assert.equal((await read(api+'/diagnostics',op)).psina,false)
    const grant={action:'grant',login:'ops',page:'one',revision:1,seconds:60}
    await change(grant,403,op)
    await change({...grant,seconds:0},400)
    await change({...grant,revision:8},409)
    await change(grant)
    assert.deepEqual((await read(pages,op)).pages.map(p=>p.id),['one'])
    assert.equal((await read(pages+'/one',op)).body,'BODY')
    await restricted(op,'hidden')
    for(const path of ['/history','/revisions/1','/export']){
      assert.equal((await request(pages+'/one'+path,op)).status,404)
    }
    const edit={title:'Документ',body:'v2',base_revision:1}
    assert.equal((await request(pages+'/one',op,edit,'PUT')).status,403)
    await change({action:'revoke',login:'ops',page:'one'})
    await restricted(op,'one')
    assert.deepEqual((await read(pages+'?q='+encodeURIComponent('Документ'),op)).pages,[])
    await change({...grant,seconds:1})
    await wait(1150)
    await restricted(op,'one')
    assert.deepEqual((await read(pages,op)).pages,[])
    await change(grant)
    await change({action:'group',name:'Чтение',permission:'reader'})
    await change({action:'group',name:'Редакция',permission:'editor'})
    const membership={action:'membership',login:'reader',team:'Чтение',add:true}
    await change({...membership,login:'ops'},400)
    await change(membership)
    assert.equal((await read(pages,member)).pages.length,2)
    assert.equal((await read(pages+'/hidden/history',member)).length,2)
    assert.equal((await read(pages+'/hidden/revisions/1',member)).body,'PRIVATE-1')
    assert.equal(await (await request(pages+'/hidden/export',member)).text(),'PRIVATE-2')
    assert.equal((await request(pages+'/one',member,edit,'PUT')).status,403)
    await change({...membership,team:'Редакция'})
    assert.equal((await request(pages+'/one',member,edit,'PUT')).status,200)
    await restricted(op,'one')
    await change({...membership,team:'Редакция',add:false})
    assert.equal((await read(pages,member)).write,false)
    await change({...membership,add:false})
    await restricted(member,'one')
    await change(membership)
    await change({action:'enabled',login:'reader',enabled:false})
    assert.equal((await request(pages,member)).status,401)
    await auth('reader',memberPass,401)
    await change({action:'enabled',login:'reader',enabled:true})
    assert.equal((await request(pages,member)).status,401)
    const fresh=await auth('reader',memberPass)
    const newPass=password()
    await change({action:'password',login:'reader',password:newPass})
    assert.equal((await request(pages,fresh)).status,401)
    await auth('reader',memberPass,401)
    const third=await auth('reader',newPass)
    assert.equal((await request('/auth/logout',third,null,'POST')).status,204)
    assert.equal((await request(pages,third)).status,401)
    for(let i=0;i<8;i++)await auth('absent',opPass,401)
    await auth('absent',opPass,429)
    const panel=await read(admin,owner)
    assert.equal(panel.grants.length,0)
    assert.ok(panel.audit.some(e=>e.action==='read'&&e.actor==='ops'&&e.target==='one'))
    for(const event of ['read','grant','revoke','join','leave','disable','publish']){
      assert.ok(panel.audit.some(e=>e.action===event))
    }
    for(const secret of [opPass,memberPass,newPass,op,member,'$argon2','PRIVATE-1']){
      assert.equal(JSON.stringify(panel).includes(secret),false)
    }
    await app.stop()
    app=await launch(file)
    assert.equal((await request(pages,op)).status,401)
    const renewed=await auth('reader',newPass)
    assert.equal((await read(pages+'/one',renewed)).revision,2)
    assert.equal((await read(pages+'/hidden',renewed)).body,'PRIVATE-2')
  }finally{
    await app?.stop()
    await rm(dir,{recursive:true,force:true})
  }
})
