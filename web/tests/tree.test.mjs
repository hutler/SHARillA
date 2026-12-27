import assert from 'node:assert/strict'
import {test} from 'node:test'
import {mkdtemp,rm} from 'node:fs/promises'
import {readFile} from 'node:fs/promises'
import {tmpdir} from 'node:os'
import {join} from 'node:path'
import {DatabaseSync} from 'node:sqlite'
import {randomBytes} from 'node:crypto'
import {keyHeaders,launch,owner} from './service.mjs'

const pages='/api/v1/pages',admin='/api/v1/admin',tree='/api/v1/tree'
const rules=(...groups)=>({groups,psina:false})

test('M03 · M02 data, nested permissions, exact grants, move preview, archive and restart',async()=>{
  const dir=await mkdtemp(join(tmpdir(),'sharilla-tree-'))
  const file=join(dir,'m02.db')
  let app
  try{
    const old=new DatabaseSync(file)
    old.exec("CREATE TABLE pages (id TEXT NOT NULL,revision INTEGER NOT NULL,title TEXT NOT NULL,body TEXT NOT NULL,PRIMARY KEY(id,revision)); INSERT INTO pages VALUES ('old',1,'Архив','Первая'),('old',2,'Старт','Вторая')")
    old.exec(await readFile(new URL('../../src/access.sql',import.meta.url),'utf8'))
    old.exec("INSERT INTO teams(name,permission) VALUES ('QA','reader')")
    old.close()
    app=await launch(file)
    async function request(path,key=owner,data=null,status=200,method=data?'POST':'GET'){
      const r=await fetch(app.url+path,{method,headers:{...keyHeaders(key),'Content-Type':'application/json'},
        body:data?JSON.stringify(data):undefined})
      assert.equal(r.status,status,path+' '+(data?.action??method))
      assert.equal(r.headers.get('cache-control'),'no-store')
      if(status===404)assert.equal(await r.text(),'')
      if(status===200)return r.json()
    }
    const change=(data,key=owner,status=200)=>request(tree,key,data,status)
    const list=key=>request(pages,key)
    const space=async id=>(await list()).spaces.find(s=>s.id===id)
    const cmd=(data,status=204)=>request(admin,owner,data,status)
    const configure=async(id,policy,manager='')=>{
      const s=await space(id)
      return change({action:'settings',space_id:id,stamp:s.stamp,title:s.title,manager,policy})
    }
    const setRule=async(id,rule,spaceId='main')=>change({action:'policy',id,stamp:(await space(spaceId)).stamp,rule})
    const add=async(title,parent_id=null,space_id='main',key=owner,status=200)=>
      request(pages,key,{title,body:'BODY '+title,base_revision:0,space_id,parent_id},status)
    const deny=async(key,id)=>{
      for(const path of ['','/history','/revisions/1','/export'])await request(pages+'/'+id+path,key,null,404)
    }
    const auth=async(login,password)=>(await request('/auth/local',null,{login,password})).session
    const secrets={}
    for(const login of ['writer','reader','manager','ops']){
      secrets[login]=randomBytes(18).toString('hex')
      await cmd({action:'account',kind:login==='ops'?'operator':'member',login,password:secrets[login]})
    }
    const [writer,reader,manager,ops]=Object.entries(secrets)
    const w=await auth(...writer),r=await auth(...reader),m=await auth(...manager),o=await auth(...ops)
    assert.equal((await list()).teams.QA,'reader')
    await cmd({action:'group',name:'Арт',permission:'editor'})
    for(const [login,team] of [['writer','Арт'],['writer','QA'],['reader','QA']]){
      await cmd({action:'membership',login,team,add:true})
    }
    assert.equal((await list(w)).pages[0].space_id,'main')
    assert.equal((await request(pages+'/old/revisions/1',w)).body,'Первая')
    const {space_id:project}=await change({action:'create_space',title:'Проект'})
    assert.deepEqual((await list(w)).spaces.map(s=>s.id),['main'])
    await request(pages,w,{space_id:project,stamp:'wrong',base_revision:0,title:'Нет',body:''},404)
    await configure(project,rules('QA'),'manager')
    assert.equal((await list(m)).spaces[0].manage,true)
    assert.equal((await list(w)).spaces.find(s=>s.id===project).write,false)
    await add('Запрет',null,project,w,403)
    const root=await add('Разработка',null,'main',w)
    const branch=await add('Закрытый узел',root.id,'main',w)
    const child=await add('Секрет',branch.id,'main',w)
    const before=(await space('main')).stamp
    await change({action:'policy',id:branch.id,stamp:before,rule:rules('Арт')},r,403)
    await setRule(branch.id,rules('Арт'))
    await change({action:'policy',id:root.id,stamp:before,rule:null},owner,409)
    await deny(r,child.id)
    assert.deepEqual((await request(pages+'?q='+encodeURIComponent('Секрет'),r)).pages,[])
    assert.equal((await list(r)).pages.length,2)
    assert.equal((await list(r)).pages[0].effective,undefined)
    await request(pages+'/'+child.id,r,{base_revision:1,title:'Нельзя',body:''},404,'PUT')
    await add('Нельзя',branch.id,'main',r,404)
    await setRule(child.id,rules('QA'))
    await deny(r,child.id)
    await deny(w,child.id)
    await setRule(child.id,null)
    await cmd({action:'grant',login:'ops',page:child.id,revision:1,seconds:60})
    const limited=await list(o)
    assert.equal(limited.pages.length,1)
    assert.equal(limited.pages[0].space_id,'shared')
    assert.equal(limited.pages[0].parent_id,undefined)
    assert.ok(!JSON.stringify(limited).includes('Разработка'))
    await setRule(branch.id,null)
    await deny(o,child.id)
    assert.equal((await request(pages+'/'+child.id,r)).body,'BODY Секрет')
    const stamp=(await space('main')).stamp
    await change({action:'move',id:root.id,space_id:'main',parent_id:child.id,stamp},owner,400)
    const dest=await add('Тестирование',null,project,m)
    const move={action:'move',id:branch.id,space_id:project,parent_id:dest.id,stamp}
    await change(move,m,404)
    const projectStamp=(await space(project)).stamp
    await change({action:'settings',space_id:project,title:'Переименовать',manager:'manager',policy:rules('QA'),stamp:projectStamp},m,403)
    await change({action:'archive',space_id:project,id:root.id,archived:true,stamp:projectStamp},m,404)
    await change({...move,id:dest.id,stamp:(await space(project)).stamp,space_id:'main',parent_id:null},m,403)
    const preview=await change(move)
    assert.equal(preview.count,2)
    assert.equal(preview.changes.length,2)
    assert.equal((await list()).pages.find(p=>p.id===child.id).space_id,'main')
    const edit={base_revision:1,title:'Новое имя',body:'Важный текст'}
    await request(pages+'/'+child.id,w,edit,200,'PUT')
    await change({...move,confirm:preview.confirm},owner,409)
    const noGrants=await change(move)
    await cmd({action:'grant',login:'ops',page:child.id,revision:2,seconds:60})
    await change({...move,confirm:noGrants.confirm},owner,409)
    const updated=await change(move)
    assert.equal(updated.operator_grants,1)
    await change({...move,confirm:updated.confirm})
    await change({...move,confirm:updated.confirm},owner,409)
    await deny(o,child.id)
    const after=(await list(w)).pages.find(p=>p.id===child.id)
    assert.equal(after.space_id,project)
    assert.equal(after.parent_id,branch.id)
    assert.equal(after.revision,2)
    assert.equal(after.write,false)
    assert.equal((await request(pages+'/'+child.id+'/revisions/1',w)).body,'BODY Секрет')
    await request(pages+'/'+child.id,w,{...edit,base_revision:2},403,'PUT')
    await change({action:'policy',id:branch.id,stamp:(await space(project)).stamp,rule:rules()},m)
    await deny(w,child.id)
    assert.equal((await request(pages+'/'+child.id,m)).body,'Важный текст')
    const archive=async(id,archived)=>change({action:'archive',id,space_id:project,stamp:(await space(project)).stamp,archived})
    await archive(branch.id,true)
    await deny(m,child.id)
    assert.equal((await list(w)).archived.length,0)
    await cmd({action:'grant',login:'ops',page:child.id,revision:2,seconds:60},409)
    await archive(branch.id,false)
    await archive(null,true)
    await deny(m,dest.id)
    assert.equal((await list(r)).spaces.length,1)
    const archived=(await list()).archived.find(s=>s.space_id===project)
    await change({action:'archive',archived:false,space_id:project,stamp:archived.stamp})
    await app.stop()
    app=await launch(file)
    const restored=(await list()).pages.find(p=>p.id===child.id)
    assert.equal(restored.parent_id,branch.id)
    assert.equal(restored.space_id,project)
    assert.equal(restored.revision,2)
    await deny(await auth('writer',secrets.writer),child.id)
    assert.equal((await request(pages+'/old')).revision,2)
  }finally{
    await app?.stop()
    await rm(dir,{recursive:true,force:true})
  }
})
