import {test} from 'node:test'
import assert from 'node:assert/strict'
import {mkdtemp,rm} from 'node:fs/promises'
import {tmpdir} from 'node:os'
import {join} from 'node:path'
import {chromium} from 'playwright-core'
import {launch,owner,keyHeaders} from './service.mjs'

const source=['## Раздел','','Прежний текст','','[ссылка](https://example.org) и **текст**  ',
  '','~~~unknown','  { "keep": true }','~~~','','~~~js','const a = 1','~~~','',
  '| Кто | Что |','| :--- | ---: |','| Анна | Релиз |','','![external](https://example.org/1.png)',''].join('\r\n')
const png='iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII='
const pages='/api/v1/pages',drafts='/api/v1/drafts'

async function scenario(run){
  const dir=await mkdtemp(join(tmpdir(),'sharilla-editor-'))
  let app,browser
  try{
    app=await launch(join(dir,'book.db'),'--files',join(dir,'images'))
    const request=async(path,data,method=data?'POST':'GET')=>{
      const r=await fetch(app.url+path,{method,headers:{...keyHeaders(),'Content-Type':'application/json'},
        body:data?JSON.stringify(data):undefined})
      assert.equal(r.status,200,path)
      return r.json()
    }
    const doc=await request(pages,{title:'Памятка',body:source,base_revision:0})
    const path=pages+'/'+doc.id
    browser=await chromium.launch({channel:'chrome',headless:true})
    const p=await browser.newPage()
    p.setDefaultTimeout(10000)
    const errors=[]
    p.on('pageerror',e=>errors.push(e.message))
    p.on('request',r=>{if(r.url().includes('example.org'))errors.push('external request')})
    const click=name=>p.getByRole('button',{name,exact:true}).click()
    async function login(){
      await p.locator('#key').fill(owner)
      await click('Войти')
      await p.getByRole('button',{name:'Редактировать',exact:true}).waitFor()
    }
    await p.goto(app.url+'/#/page/'+doc.id)
    await login()
    await click('Редактировать')
    const field=p.getByLabel('Текст страницы')
    const saved=()=>p.getByText('✓ Черновик сохранён',{exact:true}).waitFor()
    await run({p,click,login,request,path,field,saved,doc})
    assert.deepEqual(errors,[])
  }finally{
    await browser?.close()
    await app?.stop()
    await rm(dir,{recursive:true,force:true})
  }
}

test('M06 · modes, byte-exact draft, isolated visual edit, reload, diff and publish',()=>scenario(
  async({p,click,login,request,path,field,saved})=>{
    await click('Оглавление')
    await click('## Раздел')
    assert.equal(await field.evaluate(el=>el.selectionStart),0)
    await click('Визуальный')
    await click('Свернуть или раскрыть раздел Раздел')
    assert.equal(await p.locator('.rich table').isVisible(),false)
    await click('Свернуть или раскрыть раздел Раздел')
    await p.locator('.rich table').waitFor()
    await click('Рядом')
    await p.locator('.split article strong').waitFor()
    await click('Markdown')
    await field.press('Control+s')
    await saved()
    const [{id}]=await request(drafts)
    assert.equal((await request(drafts+'/'+id)).body,source)
    await click('Визуальный')
    await p.locator('.rich p[contenteditable=true]').first().fill('Новый абзац')
    await saved()
    const after=source.replace('Прежний текст','Новый абзац')
    assert.equal((await request(drafts+'/'+id)).body,after)
    assert.equal((await request(path)).revision,1)
    await p.reload()
    await login()
    await click('Мои черновики')
    await click('Продолжить')
    await click('Изменения')
    await p.locator('.comparison .added').filter({hasText:'Новый абзац'}).waitFor()
    await p.locator('.comparison .removed').filter({hasText:'Прежний текст'}).waitFor()
    await click('Сохранить')
    await p.getByText('Ревизия 2',{exact:true}).waitFor()
    assert.equal((await request(path)).body,after)
    assert.deepEqual(await request(drafts),[])
  }))

test('M06 · formatting, history, cards, editable table, clipboard image, responsive split',()=>scenario(
  async({p,click,field,request,path,doc})=>{
    await click('Рядом')
    await field.fill('Альфа')
    await field.selectText()
    await click('Жирный')
    await p.locator('.split article strong').filter({hasText:'Альфа'}).waitFor()
    await click('Отменить правку')
    assert.equal(await field.inputValue(),'Альфа')
    await click('Повторить правку')
    assert.equal(await field.inputValue(),'**Альфа**')
    await field.press('Control+End')
    await field.press('Enter')
    await field.press('Enter')
    await field.press('/')
    await click('Карточка страницы')
    await p.getByLabel('Связанная страница').selectOption(doc.id)
    await click('Вставить карточку')
    await p.locator('.split .page-card').waitFor()
    await click('Таблица')
    await click('Визуальный')
    await click('＋ Строка')
    await click('＋ Столбец')
    await p.getByRole('textbox',{name:'Ячейка 3, 3'}).fill('Результат')
    await p.locator('.rich p[contenteditable=true]').last().evaluate((el,png)=>{
      el.focus()
      const data=new DataTransfer()
      data.items.add(new File([Uint8Array.from(atob(png),c=>c.charCodeAt(0))],'demo.png',{type:'image/png'}))
      el.dispatchEvent(new ClipboardEvent('paste',{bubbles:true,cancelable:true,clipboardData:data}))
    },png)
    await p.waitForFunction(()=>document.querySelector('.rich img')?.naturalWidth===1)
    await p.getByLabel('Описание изображения').fill('Снимок')
    await click('Рядом')
    await p.setViewportSize({width:390,height:844})
    await p.locator('.split td').filter({hasText:'Результат'}).waitFor()
    assert.equal(await p.evaluate(()=>document.body.scrollWidth<=innerWidth),true)
    await click('На весь экран')
    await click('Свернуть редактор')
    await click('Сохранить')
    await p.getByText('Ревизия 2',{exact:true}).waitFor()
    await p.waitForFunction(()=>document.querySelector('article img[alt="Снимок"]')?.naturalWidth===1)
    assert.match((await request(path)).body,/!\[Снимок\]\(sharilla-image:/)
  }))

test('M06 · stale publication requires explicit review and preserves the other revision',()=>scenario(
  async({p,click,field,request,path,saved})=>{
    await field.press('Control+Home')
    await field.pressSequentially('abcd')
    assert.ok((await field.inputValue()).startsWith('abcd## Раздел'))
    await field.fill('Мой текст')
    await saved()
    await request(path,{title:'Памятка',body:'Их текст',base_revision:1},'PUT')
    await click('Сохранить')
    await p.locator('.comparison .removed').filter({hasText:'Их текст'}).waitFor()
    assert.equal(await p.getByRole('button',{name:'Сохранить',exact:true}).isDisabled(),true)
    assert.equal((await request(path)).body,'Их текст')
    await click('Принять текущую версию за основу')
    await field.fill('Их текст\n\nМой текст')
    await click('Сохранить')
    await p.getByText('Ревизия 3',{exact:true}).waitFor()
    assert.equal((await request(path)).body,'Их текст\n\nМой текст')
  }))

test('M06 · drop into a new page, edit caption, save privately and discard',()=>scenario(
  async({p,click,request,field})=>{
    await click('В черновики')
    await click('＋ Новая страница')
    await p.getByLabel('Название страницы').fill('Рабочая запись')
    await field.evaluate((el,png)=>{
      const data=new DataTransfer()
      data.items.add(new File([Uint8Array.from(atob(png),c=>c.charCodeAt(0))],'drop.png',{type:'image/png'}))
      el.dispatchEvent(new DragEvent('drop',{bubbles:true,cancelable:true,dataTransfer:data}))
    },png)
    await p.waitForFunction(()=>document.querySelector('.composer textarea').value.includes('sharilla-image:'))
    await click('Визуальный')
    await p.getByLabel('Описание изображения').fill('Пример')
    await click('В черновики')
    await p.locator('.draft strong').filter({hasText:'Рабочая запись'}).waitFor()
    const [{id}]=await request(drafts)
    assert.match((await request(drafts+'/'+id)).body,/!\[Пример\]/)
    await click('Удалить')
    await click('Удалить навсегда')
    await p.getByText('Пока нет черновиков.',{exact:false}).waitFor()
    assert.deepEqual(await request(drafts),[])
    assert.equal((await request(pages)).pages.length,1)
  }))
