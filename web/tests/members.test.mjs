import assert from 'node:assert/strict'
import {test} from 'node:test'
import {randomBytes} from 'node:crypto'
import {chromium} from 'playwright-core'
import {launch,owner,keyHeaders} from './service.mjs'

const click=(p,name)=>p.getByRole('button',{name,exact:true}).click()
const label=(p,name)=>p.getByLabel(name,{exact:true})
async function signIn(p,url,login,password){
  await p.goto(url)
  await click(p,'По логину')
  await label(p,'Логин').fill(login)
  await label(p,'Пароль').fill(password)
  await click(p,'Войти')
  await p.locator('header').waitFor()
}

test('M02 · owner, reader and operator in separate browser contexts',async()=>{
  const app=await launch(':memory:')
  let browser
  try{
    const r=await fetch(app.url+'/api/v1/pages',{method:'POST',headers:{...keyHeaders(),'Content-Type':'application/json'},
      body:JSON.stringify({title:'Документ',body:'Закрытый материал',base_revision:0})})
    const doc=await r.json()
    browser=await chromium.launch({channel:'chrome',headless:true})
    const admin=await browser.newPage()
    const member=await browser.newPage()
    const operator=await browser.newPage({viewport:{width:390,height:810}})
    const errors=[]
    for(const p of [admin,member,operator]){
      p.setDefaultTimeout(11000)
      p.on('pageerror',e=>errors.push(e.name))
    }
    await admin.goto(app.url)
    await admin.locator('#key').fill(owner)
    await click(admin,'Войти')
    await click(admin,'Управление доступом')
    const secrets={alice:randomBytes(20).toString('hex'),ops:randomBytes(20).toString('hex')}
    for(const [login,role] of [['alice','member'],['ops','operator']]){
      await label(admin,'Логин').fill(login)
      await label(admin,'Пароль').fill(secrets[login])
      await admin.getByRole('combobox',{name:'Роль',exact:true}).selectOption(role)
      await click(admin,'Создать аккаунт')
      await admin.locator('strong').filter({hasText:login}).waitFor()
    }
    await click(admin,'Группы')
    await label(admin,'Название группы').fill('Отдел')
    await click(admin,'Создать группу')
    await admin.getByRole('combobox',{name:'Участник',exact:true}).selectOption('alice')
    await admin.getByRole('combobox',{name:'Группа',exact:true}).selectOption('Отдел')
    await click(admin,'Добавить в группу')
    await admin.getByText('Исключить').waitFor()
    await signIn(member,app.url,'alice',secrets.alice)
    await member.getByText('Закрытый материал').waitFor()
    assert.equal(await member.getByText('Редактировать').count(),0)
    await click(member,'История')
    await member.getByText('v1 · Документ').waitFor()
    await click(admin,'Исключить')
    await admin.getByText('Участник исключён').waitFor()
    await click(member,'Обновить')
    await member.getByText('Нет доступных страниц').waitFor()
    assert.equal(await member.getByText('Закрытый материал').count(),0)
    await signIn(operator,app.url,'ops',secrets.ops)
    await operator.getByText('Нет доступных страниц').waitFor()
    await click(admin,'Временный доступ')
    await admin.getByRole('combobox',{name:'Оператор',exact:true}).selectOption('ops')
    await admin.getByRole('combobox',{name:'Страница',exact:true}).selectOption(doc.id)
    await click(admin,'Выдать доступ')
    await admin.getByText('Отозвать').waitFor()
    await click(operator,'Обновить')
    await operator.getByText('Закрытый материал').waitFor()
    assert.equal(await operator.getByText('История').count(),0)
    assert.equal(await operator.getByText('Скачать .md').count(),0)
    await click(admin,'Отозвать')
    await admin.getByText('Доступ отозван').waitFor()
    await operator.getByText('Нет доступных страниц').waitFor()
    assert.equal(await operator.getByText('Закрытый материал').count(),0)
    await click(admin,'Журнал')
    await admin.getByText('Чтение оператором').waitFor()
    await admin.getByText('Отзыв доступа').waitFor()
    assert.deepEqual(errors,[])
  }finally{
    await browser?.close()
    await app.stop()
  }
})
