import {test} from 'node:test'
import assert from 'node:assert/strict'
import {mkdtemp,rm} from 'node:fs/promises'
import {tmpdir} from 'node:os'
import {join} from 'node:path'
import {chromium} from 'playwright-core'
import {launch,owner,keyHeaders} from './service.mjs'

test('standalone · browser, Markdown, stale write, restart',async()=>{
  const dir=await mkdtemp(join(tmpdir(),'sharilla-test-'))
  const file=join(dir,'book.db')
  let app,browser
  try{
    app=await launch(file)
    const pages=app.url+'/api/v1/pages'
    assert.equal((await fetch(pages)).status,401)
    assert.equal((await fetch(app.url+'/auth/psina/start',{method:'POST'})).status,404)
    browser=await chromium.launch({channel:'chrome',headless:true})
    const page=await browser.newPage()
    page.setDefaultTimeout(6000)
    await page.goto(app.url)
    await page.locator('#key').fill(owner)
    await page.getByText('Войти',{exact:true}).click()
    await page.getByText('Новая страница',{exact:false}).click()
    await page.getByLabel('Название страницы').fill('Инструкция')
    await page.getByLabel('Текст страницы').fill('**Тест** <img src=x> ![test](https://example.org/x)')
    await page.getByText('Предпросмотр').click()
    await page.locator('article strong').waitFor()
    assert.equal(await page.locator('article img').count(),0)
    await page.getByText('Сохранить').click()
    await page.getByText('Ревизия 1').waitFor()
    const headers=keyHeaders()
    const {pages:[entry]}=await (await fetch(pages,{headers})).json()
    const url=pages+'/'+entry.id
    const update=body=>fetch(url,{method:'PUT',headers:{...headers,'Content-Type':'application/json'},
      body:JSON.stringify({title:'Инструкция',base_revision:1,body})})
    assert.equal((await update('новая')).status,200)
    assert.equal((await update('конфликт')).status,409)
    await app.stop()
    app=await launch(file)
    const restored=await (await fetch(app.url+'/api/v1/pages/'+entry.id,{headers})).json()
    assert.equal(restored.revision,2)
    assert.equal(restored.body,'новая')
  }finally{
    await browser?.close()
    await app?.stop()
    await rm(dir,{recursive:true,force:true})
  }
})
