import assert from 'node:assert/strict'
import {test} from 'node:test'
import {randomBytes} from 'node:crypto'
import {mkdtemp,rm} from 'node:fs/promises'
import {tmpdir} from 'node:os'
import {join} from 'node:path'
import {spawnSync} from 'node:child_process'
import {DatabaseSync} from 'node:sqlite'
import {binary,launch,keyHeaders,owner} from './service.mjs'
import {chromium} from 'playwright-core'
import {postgres} from './postgres.mjs'

const pages='/api/v1/pages'
const secret=randomBytes(20).toString('hex')
const card=id=>'~~~sharilla-page\n'+id+'\n~~~'
const intro='Пролог 🚀\r\n\r\n## Начало\r\n~~~future-widget\r\n# Это код\r\n { "x": 1 }  \r\n~~~\r\n\r\n'
const last='### Проверка\r\n- [x] Сборка\r\n\r\n| A | B |\r\n|---|---|\r\n| 1 | 2 |\r\n'
const source=intro+'## Раздел\r\nДо\r\n\r\n'+last

function client(app){
  async function req(path,key=owner,data=null,status=200,method=data?'POST':'GET'){
    const r=await fetch(app.url+path,{method,headers:{...keyHeaders(key),'Content-Type':'application/json'},
      body:data?JSON.stringify(data):undefined})
    assert.equal(r.status,status,method+' '+path)
    assert.equal(r.headers.get('cache-control'),'no-store')
    if(status===404)assert.equal(await r.text(),'')
    if(status===200)return r.headers.get('content-type').startsWith('text/markdown')?r.text():r.json()
  }
  return {
    req,
    command:data=>req('/api/v1/admin',owner,data,204),
    login:async login=>(await req('/auth/local',null,{login,password:secret})).session,
    create:(title,body)=>req(pages,owner,{title,body,base_revision:0})
  }
}

async function scenario(db){
  const app=await launch(db)
  try{
    const {req,create,command,login}=client(app)
    await command({action:'account',kind:'member',login:'reader',password:secret})
    await command({action:'group',name:'QA',permission:'reader'})
    await command({action:'membership',login:'reader',team:'QA',add:true})
    const r=await login('reader')
    const doc=await create('Руководство',source)
    const base=pages+'/'+doc.id
    assert.deepEqual(doc.sections.map(s=>s.title),['Начало','Раздел','Проверка'])
    const sec=doc.sections[1]
    assert.equal(Buffer.from(source).subarray(sec.start,sec.end).toString(),'## Раздел\r\nДо\r\n\r\n')
    const sectionPath=base+'/sections/'+sec.id
    assert.equal((await req(sectionPath,r)).body,'## Раздел\r\nДо\r\n\r\n')
    const patch=(body,status=200,key=owner)=>req(base+'/sections/'+sec.id,key,{body,base_revision:1},status,'PATCH')
    await patch('## Запрет',403,r)
    await patch('## Новое\n~~~опасно',400)
    await patch('## Новое\n## Лишнее',400)
    await patch('без заголовка',400)
    const replacement='## Инструкция\nПосле\n\n'
    const changed=await patch(replacement)
    assert.equal((await req(sectionPath+'?revision=1',r)).body,'## Раздел\r\nДо\r\n\r\n')
    assert.equal((await req(sectionPath,r)).body,replacement)
    assert.equal(changed.revision,2)
    assert.equal(changed.body,intro+replacement+last)
    const ids=p=>p.sections.map(s=>s.id)
    assert.deepEqual(ids(changed),ids(doc))
    await patch('## Устарело',409)
    const next=await req(base,owner,{title:'Новая страница',body:changed.body.replace('Инструкция','Перенос'),base_revision:2},200,'PUT')
    assert.deepEqual(ids(next),ids(doc))
    assert.equal((await req(base+'/revisions/1',r)).body,source)
    const link='[Подробности](#/page/'+doc.id+'/v/1/section/'+sec.id+')'
    const ref=await create('См. также',link)
    const embed=await create('Карточка',card(doc.id))
    const path=pages+'/'+embed.id+'/export'
    assert.equal(await req(path,r),embed.body)
    assert.equal(await req(path+'?portable=true',r),'[Новая страница](#/page/'+doc.id+') · v3')
    assert.deepEqual((await req(base+'/backlinks',r)).map(e=>e.id),[embed.id,ref.id])
    const restore=base+'/revisions/1/restore'
    await req(restore,r,{base_revision:3},403)
    await req(restore,owner,{base_revision:1},409)
    const restored=await req(restore,owner,{base_revision:3})
    assert.equal(restored.revision,4)
    assert.equal(restored.body,source)
    assert.deepEqual(ids(restored),ids(doc))
    assert.equal(await req(base+'/export?revision=2'),changed.body)
    assert.equal((await req('/api/v1/search?q='+encodeURIComponent('После'))).total,0)
    const stamp=(await req(pages)).spaces[0].stamp
    await req('/api/v1/tree',owner,{action:'policy',id:doc.id,stamp,rule:{groups:[],psina:false}})
    assert.equal(await req(path+'?portable=true',r),'Запись недоступна')
    assert.equal(await req(path+'?portable=true&revision=1',r),'Запись недоступна')
    await req(sectionPath,r,null,404)
    await req(sectionPath+'?revision=1',r,null,404)
    await req(base+'/export?revision=2',r,null,404)
    await req(base+'/revisions/1',r,null,404)
    await req(restore,r,{base_revision:4},404)
    await patch('## Не видно',404,r)
    return {path,base,ids:ids(doc),embed}
  }finally{await app.stop()}
}

test('M05 · SQLite section patch, historical links, restore and optional cards',async()=>{
  const dir=await mkdtemp(join(tmpdir(),'sharilla-sections-'))
  try{
    const file=join(dir,'content.db')
    const {base,path,embed}=await scenario(file)
    const off=await launch(file,'--no-page-cards')
    try{
      const {req}=client(off)
      assert.equal((await req('/healthz')).page_cards,false)
      assert.equal(await req(path+'?portable=true'),embed.body)
      assert.equal((await req(base)).body,source)
    }finally{await off.stop()}
    const db=new DatabaseSync(file)
    db.exec('DROP TABLE section_map; PRAGMA user_version=4')
    db.close()
    const on=await launch(file)
    try{
      const {req}=client(on)
      assert.equal((await req(base)).sections.length,3)
      assert.match(await req(path+'?portable=true'),/Руководство/)
    }finally{await on.stop()}
  }finally{await rm(dir,{recursive:true,force:true})}
})

test('M05 · PostgreSQL and migration preserve section IDs',{skip:!process.env.PG_BIN},async()=>{
  const dir=await mkdtemp(join(tmpdir(),'sharilla-sections-pg-'))
  let pg
  try{
    pg=await postgres(dir)
    const file=join(dir,'content.db')
    const {base,ids}=await scenario(file)
    const migrated=spawnSync(binary,['--migrate-to-postgres','--db',file],{
      env:{...process.env,SHARILLA_POSTGRES_URL:pg.url},windowsHide:true,encoding:'utf8',timeout:30000})
    assert.equal(migrated.status,0,migrated.stderr)
    const app=await launch(pg)
    try{
      const {req}=client(app)
      const doc=await req(base)
      assert.deepEqual(doc.sections.map(s=>s.id),ids)
      const path=base+'/sections/'+ids[1]
      const updated=await req(path,owner,{body:'## Изменение\n',base_revision:4},200,'PATCH')
      assert.equal(updated.body,intro+'## Изменение\n'+last)
      const restored=await req(base+'/revisions/2/restore',owner,{base_revision:5})
      assert.equal(restored.revision,6)
      assert.deepEqual(restored.sections.map(s=>s.id),ids)
      await req(path,await client(app).login('reader'),{body:'## Запрет',base_revision:6},404,'PATCH')
    }finally{await app.stop()}
  }finally{
    pg?.stop()
    await rm(dir,{recursive:true,force:true})
  }
})

test('M05 · browser edits one section, follows links, reviews diff and revokes a live card',async()=>{
  const app=await launch(':memory:')
  let browser
  try{
    const {create,command,req}=client(app)
    await command({action:'account',kind:'member',login:'reader',password:secret})
    await command({action:'group',name:'QA',permission:'reader'})
    await command({action:'membership',login:'reader',team:'QA',add:true})
    const target=await create('Данные <img src=x onerror=alert(1)>','Закрытая запись')
    const doc=await create('Памятка',source+'\n'+card(target.id)+'\n')
    const id=doc.sections[1].id
    const route='#/page/'+doc.id
    const anchor='/section/'+id
    browser=await chromium.launch({channel:'chrome',headless:true})
    const admin=await browser.newPage()
    const reader=await browser.newPage({viewport:{width:390,height:844}})
    const click=(p,name)=>p.getByRole('button',{name,exact:true}).click()
    const errors=[]
    for(const p of [admin,reader]){
      p.setDefaultTimeout(14000)
      p.on('pageerror',e=>errors.push(e.name))
      p.on('dialog',dialog=>{errors.push('unexpected dialog');void dialog.dismiss()})
      await p.addInitScript(()=>Object.defineProperty(navigator,'clipboard',{value:{
        writeText:async text=>{window.testLink=text}
      }}))
    }
    await admin.goto(app.url+'/'+route+anchor)
    await admin.locator('#key').fill(owner)
    await click(admin,'Войти')
    await admin.locator('#section-'+id).waitFor()
    await admin.locator('article table').waitFor()
    await admin.locator('article li').filter({hasText:'☑ Сборка'}).waitFor()
    await admin.locator('article .page-card strong').filter({hasText:target.title}).waitFor()
    assert.equal(await admin.locator('article img,article script').count(),0)
    await click(admin,'Ссылка на раздел Раздел')
    await admin.waitForFunction(()=>window.testLink)
    assert.equal(await admin.evaluate(()=>window.testLink),'[Раздел]('+route+anchor+')')
    await click(admin,'Править раздел Раздел')
    const field=admin.getByLabel('Текст страницы')
    assert.equal(await field.inputValue(),'## Раздел\nДо\n\n')
    await field.fill('## Релиз\nГотово\n\n')
    await click(admin,'Изменения')
    await admin.locator('.comparison .added').filter({hasText:'Готово'}).waitFor()
    await click(admin,'Сохранить')
    await admin.getByText('Ревизия 2',{exact:true}).waitFor()
    assert.ok(admin.url().endsWith(route+anchor))
    await admin.locator('#section-'+id).filter({hasText:'Релиз'}).waitFor()
    assert.equal((await req(pages+'/'+doc.id)).body,intro+'## Релиз\r\nГотово\r\n\r\n'+last+'\n'+card(target.id)+'\n')
    await click(admin,'История')
    await click(admin,'v1 · Памятка')
    await click(admin,'Сравнить с текущей')
    await admin.locator('.comparison .removed').filter({hasText:'Готово'}).waitFor()
    await click(admin,'Ссылка на раздел Раздел')
    await admin.waitForFunction(()=>window.testLink.includes('/v/1/'))
    assert.equal(await admin.evaluate(()=>window.testLink),'[Раздел]('+route+'/v/1'+anchor+')')
    await reader.goto(app.url+'/'+route+'/v/1'+anchor)
    await click(reader,'По логину')
    await reader.locator('#login').fill('reader')
    await reader.locator('#key').fill(secret)
    await click(reader,'Войти')
    await reader.locator('#section-'+id).filter({hasText:'Раздел'}).waitFor()
    await reader.locator('.page-card strong').waitFor()
    assert.equal(await reader.getByText('Править',{exact:true}).count(),0)
    assert.equal(await reader.evaluate(()=>document.body.scrollWidth<=innerWidth),true)
    await click(admin,'Восстановить как новую ревизию')
    await admin.getByText('Ревизия 3',{exact:true}).waitFor()
    const stamp=(await req(pages)).spaces[0].stamp
    await req('/api/v1/tree',owner,{action:'policy',id:target.id,stamp,rule:{groups:[],psina:false}})
    await reader.locator('.page-card.missing').waitFor()
    assert.doesNotMatch(await reader.locator('body').innerText(),/Данные|Закрытая запись/)
    assert.equal(await reader.locator('article .page-card[href]').count(),0)
    assert.deepEqual(errors,[])
  }finally{
    await browser?.close()
    await app.stop()
  }
})
