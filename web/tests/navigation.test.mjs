import assert from 'node:assert/strict'
import {test} from 'node:test'
import {randomBytes} from 'node:crypto'
import {chromium} from 'playwright-core'
import {launch,owner,keyHeaders} from './service.mjs'

const click=(p,name)=>p.getByRole('button',{name,exact:true}).click()
const ready=(p,name)=>p.getByRole('heading',{name,exact:true,level:1}).waitFor()

test('M03 · browser tree, stable links, move, reader revocation and archive',async()=>{
  const app=await launch(':memory:')
  let browser
  try{
    const password=randomBytes(20).toString('hex')
    const login='alice'
    for(const cmd of [{action:'account',kind:'member',login,password},
      {action:'group',name:'QA',permission:'reader'},{action:'membership',login,team:'QA',add:true}]){
      const res=await fetch(app.url+'/api/v1/admin',{method:'POST',
        headers:{...keyHeaders(),'Content-Type':'application/json'},body:JSON.stringify(cmd)})
      assert.equal(res.status,204)
    }
    browser=await chromium.launch({channel:'chrome',headless:true})
    const p=await browser.newPage()
    const reader=await browser.newPage({viewport:{width:390,height:810}})
    const errors=[]
    for(const tab of [p,reader]){
      tab.setDefaultTimeout(12500)
      tab.on('pageerror',e=>errors.push(e.name))
    }
    await p.goto(app.url)
    await p.locator('#key').fill(owner)
    await click(p,'Войти')
    await click(p,'＋ Новое пространство')
    await p.getByLabel('Название пространства').fill('Проект')
    await click(p,'Создать пространство')
    await ready(p,'Здесь пока нет страниц')
    const project=await p.locator('#spaces').inputValue()
    assert.notEqual(project,'main')
    await p.locator('#spaces').selectOption('main')
    await p.locator('#spaces:enabled').waitFor()
    await p.locator('#spaces').selectOption(project)
    await click(p,'Настройки пространства')
    assert.equal(await p.getByLabel('Название пространства').inputValue(),'Проект')
    await p.getByLabel('QA · чтение').check()
    await click(p,'Сохранить настройки')
    await ready(p,'Здесь пока нет страниц')
    for(const [button,title] of [['＋ Новая страница','Раздел'],['＋ Дочерняя страница','Инструкция']]){
      await click(p,button)
      await p.getByLabel('Название страницы').fill(title)
      await p.getByLabel('Текст страницы').fill('Материал — '+title)
      await click(p,'Сохранить')
      await ready(p,title)
    }
    const link=p.url()
    assert.match(link,/#\/page\/[\w-]+$/)
    await click(p,'Свернуть Раздел')
    assert.equal(await p.locator('nav .node').count(),1)
    await click(p,'Развернуть Раздел')
    await p.locator('nav .node').filter({hasText:'Раздел'}).click()
    await ready(p,'Раздел')
    await click(p,'Переместить')
    await p.getByLabel('Куда перенести').selectOption('main')
    await click(p,'Проверить перенос')
    await p.getByText('Всего страниц — 2',{exact:false}).waitFor()
    await click(p,'Подтвердить перенос')
    await ready(p,'Раздел')
    assert.equal(await p.locator('#spaces').inputValue(),'main')
    async function signIn(){
      await reader.goto(link)
      await click(reader,'По логину')
      await reader.locator('#login').fill(login)
      await reader.locator('#key').fill(password)
      await click(reader,'Войти')
    }
    await signIn()
    await ready(reader,'Инструкция')
    assert.equal(reader.url(),link)
    assert.equal(await reader.evaluate(()=>document.body.scrollWidth<=innerWidth),true)
    await click(reader,'История')
    await reader.getByText('v1 · Инструкция').waitFor()
    await click(p,'Доступ к странице')
    await p.getByLabel('Наследовать доступ родителя').uncheck()
    await click(p,'Сохранить настройки')
    await ready(p,'Раздел')
    await reader.getByText('Страницы · 0').waitFor()
    assert.doesNotMatch(await reader.locator('body').innerText(),/Инструкция|Материал|Раздел/)
    await click(reader,'Выйти')
    await reader.locator('.welcome').waitFor()
    await signIn()
    await reader.getByRole('alert').filter({hasText:'Страница недоступна.'}).waitFor()
    await click(p,'Доступ к странице')
    await click(p,'В архив')
    await click(p,'Подтвердить архивацию')
    await click(p,'Архив · 1')
    await click(p,'Восстановить')
    await ready(p,'Раздел')
    await click(p,'Инструкция')
    await ready(p,'Инструкция')
    assert.equal(p.url(),link)
    assert.deepEqual(errors,[])
  }finally{
    await browser?.close()
    await app.stop()
  }
})
