import assert from 'node:assert/strict'
import {randomUUID} from 'node:crypto'

export async function checkA14({tracker,base,p,task,links,owner,editor,viewer,editorGeneration,
  pairing,pair,a,b,api,rpc,doc,path,signIn,click,membership,handoff,restart}){
  const {post,get}=tracker
  const list=async()=>(await get(links,viewer.token)).items
  const source={action:'from_page',project_id:p.id,task_key:task.key,page_id:doc.id,
    base_revision:2,revision:1,mode:'pinned'}
  const start=(change={},code=200,key=randomUUID(),user=a)=>rpc(user,{...source,...change},code,key)
  const decide=(handoff_id,revision=1)=>({action:'decide',handoff_id,page_id:doc.id,mode:'pinned',revision})
  await rpc(a,source,400)
  await start({project_id:'other'},404)
  await start({task_key:task.id},404)
  await start({task_key:task.key+'0'},404)
  await start({base_revision:1},409)
  await start({mode:'live'},400)
  await start({},404,randomUUID(),b)

  // A real Jira import leaves an alias accepted by tracker task lookup.
  const input={source:'Imported',mapping:{},csv:'Issue id,Issue key,Summary,Issue Type,Status\r\n1001,OLD-72,Former key,Task,Open'}
  const plan=await post(base+'/imports/plan',owner,input)
  await post(base+'/imports/'+plan.plan_id+'/apply',owner,{...input,confirmation:plan.confirmation})
  const imported=await get(base+'/tasks/OLD-72',owner)
  assert.notEqual(imported.key,'OLD-72')
  await start({task_key:'OLD-72'},404)
  assert.equal((await start({task_key:imported.key})).task.task_id,imported.id)

  const key=randomUUID()
  const draft=await start({},200,key)
  assert.deepEqual(await start({},200,key),draft)
  assert.equal(draft.task.task_id,task.id)
  assert.equal(draft.task.task_key,task.key)
  assert.equal(Object.keys(draft.task).length,7)
  assert.equal(draft.task.description,undefined)
  await start({revision:2},409,key)
  await rpc(a,decide(draft.handoff_id,2),409)
  await rpc(b,decide(draft.handoff_id),404)
  await membership('anna',false)
  await rpc(a,decide(draft.handoff_id),404)
  await membership('anna',true)
  assert.deepEqual(await list(),[])

  async function fromBrowser(mode){
    const pinned=mode==='pinned'
    const page=await signIn('anna','#/page/'+doc.id+(pinned?'/v/1':''))
    await page.setViewportSize({width:pinned?390:1440,height:850})
    await click(page,'Связать с задачей')
    const modal=page.getByRole('dialog',{name:'Привязка задачи'})
    const choice=modal.getByLabel('Версия страницы')
    await choice.waitFor()
    if(pinned)assert(await choice.isDisabled())
    else await choice.selectOption('live')
    await modal.getByLabel('Ключ задачи').fill(task.key)
    await click(page,'Проверить задачу')
    await modal.getByText(task.key+' · Release').waitFor()
    assert(!(await modal.innerText()).includes('DO NOT SHARE'))
    assert(await modal.evaluate(d=>d.scrollWidth<=d.clientWidth+1))
    let confirmation
    await page.route('**/api/v1/potask',async route=>{
      const body=route.request().postDataJSON()
      if(body.action!=='decide')return route.continue()
      if(!confirmation){
        confirmation=body
        if(pinned){
          const response=await route.fetch()
          assert.equal(response.status(),200)
          return route.abort('failed')
        }
      }else assert.deepEqual(body,confirmation)
      await route.continue()
    })
    await click(page,'Привязать задачу')
    if(pinned)await click(page,'Повторить подтверждение')
    await modal.getByText('Страница привязана к задаче.').waitFor()
    await page.close()
    assert.equal(confirmation.mode,mode)
    return confirmation
  }
  const pinned=await fromBrowser('pinned')
  const live=await fromBrowser('live')
  const first=await rpc(a,pinned)
  const current=await rpc(a,live)
  assert.equal((await list()).length,2)
  assert.notEqual(first.link_id,current.link_id)
  assert.deepEqual(await rpc(a,decide(draft.handoff_id)),first)
  const trackerHandle=await handoff({intent:'link'})
  assert.deepEqual(await rpc(a,{...live,handoff_id:trackerHandle}),current)
  assert.equal((await list()).length,2)
  const resumed=await restart()
  a=resumed.a;b=resumed.b
  assert.deepEqual(await rpc(a,pinned),first)
  const stale=await start({revision:2})
  const staleLive=await start({revision:2,mode:'live'})
  await api(path,a,{title:'V3',body:'Changed',base_revision:2},200,'PUT')
  await rpc(a,decide(stale.handoff_id,2),409)
  await rpc(a,{...decide(staleLive.handoff_id,2),mode:'live'},409)
  const items=await list()
  assert.equal(items.length,2)
  const pin=items.find(row=>row.link_id===first.link_id)
  const latest=items.find(row=>row.link_id===current.link_id)
  assert.deepEqual([pin.title,pin.revision,latest.title,latest.revision],['V1',1,'V3',3])
  const open=await get(links+'/'+pin.link_id+'?link_revision=1&revision=1',viewer.token)
  const page=await signIn('boris',new URL(open.url).pathname)
  await page.locator('article').filter({hasText:'Private v1'}).waitFor()
  await page.close()

  const unlink={action:'decide',handoff_id:await handoff({intent:'unlink',link_id:pin.link_id,link_revision:1})}
  await rpc(a,unlink)
  const replacement=decide((await start({base_revision:3})).handoff_id)
  const [one,two]=await Promise.all([rpc(a,replacement),rpc(a,replacement)])
  assert.deepEqual(one,two)
  assert.notEqual(one.link_id,pin.link_id)
  await rpc(a,unlink)
  assert.deepEqual(await rpc(a,pinned),first)
  assert.equal((await list()).find(row=>row.mode==='pinned').link_id,one.link_id)

  const changed=decide((await start({base_revision:3,revision:2})).handoff_id,2)
  await tracker.patch(base+'/tasks/'+task.id,owner,{priority:'high'},task.revision)
  await rpc(a,changed,409)
  const pending=decide((await start({base_revision:3,revision:2})).handoff_id,2)
  const opened=await signIn('anna','#/page/'+doc.id)
  await click(opened,'Связать с задачей')
  await opened.getByLabel('Ключ задачи').fill(task.key)
  await click(opened,'Проверить задачу')
  const heading=opened.getByText(task.key+' · Release')
  await heading.waitFor()
  await post(pairing+'/revoke',editor.token,{generation:editorGeneration})
  await heading.waitFor({state:'detached'})
  assert.equal(await opened.getByRole('button',{name:'Привязать задачу'}).count(),0)
  await opened.close()
  await rpc(a,pending,404)
  await rpc(a,{action:'revoke'})
  await pair(editor,a,b)
  await rpc(a,pending,404)
  const closed=decide((await start({base_revision:3,revision:2})).handoff_id,2)
  await rpc(a,{action:'revoke'})
  await rpc(a,closed,404)
  assert.equal((await list()).length,2)
}
