<script lang="ts">
  import {onMount} from 'svelte'
  import type {Api} from './editing'
  import type {Entry} from './library'
  let {api,pages,handoff,close}:{api:Api,pages:Entry[],handoff:string,close:()=>void}=$props()
  let modal:HTMLDialogElement
  type Pair={tracker:string,project_id:string,space_id:string,login:string,remote?:string}
  type Task={task:{task_key:string,title:string},intent:'link'|'unlink',space_id:string,link?:{title:string,revision:number}}
  let pair=$state<Pair>(),pending=$state<{username:string,confirmation:string}>(),task=$state<Task>()
  let code=$state(''),message=$state(''),busy=$state(false),pageId=$state(''),rev=$state(0),mode=$state('pinned')
  let finished=$state(false)
  const choices=$derived(pages.filter(p=>p.space_id===task?.space_id&&p.write))
  const selected=$derived(choices.find(p=>p.id===pageId))
  const call=(action:string,data:object={})=>api('/api/v1/potask','POST',{action,...data})
  async function run(work:()=>Promise<void>){
    if(busy)return
    busy=true;message=''
    try{await work()}catch(e){
      message=e instanceof Error?e.message:'Связь недоступна.'
      pending=undefined;task=undefined
    }finally{busy=false}
  }
  async function inspect(){
    const pairing_code=code.trim();code=''
    pending=await call('inspect',{pairing_code})
  }
  async function confirm(){
    await call('approve',{confirmation:pending?.confirmation})
    pending=undefined;finished=true;message='Подтвердите связь в исходном сеансе POTaskUHA.'
  }
  async function revoke(){
    const reply=await call('revoke')
    finished=true
    message=reply.notified?'Связь отозвана в обеих системах.':'Связь закрыта здесь. Уведомить трекер не удалось.'
  }
  async function review(){
    task=await call('review',{handoff_id:handoff})
  }
  async function decide(){
    const remove=task?.intent==='unlink'
    await call('decide',{handoff_id:handoff,...(remove?{}:{page_id:pageId,mode,revision:mode==='live'?selected?.revision:rev})})
    finished=true;task=undefined
    message=remove?'Связь снята. Страница сохранена.':'Страница привязана к задаче.'
  }
  onMount(()=>{
    modal.showModal()
    void run(async()=>{pair=await call('status');if(handoff)await review()})
    const t=setInterval(()=>{if(task&&!finished&&!busy)void run(review)},5000)
    return ()=>clearInterval(t)
  })
</script>
<dialog bind:this={modal} oncancel={close} aria-label="Связь с POTaskUHA">
  <div class="bar"><strong>POTaskUHA</strong><button onclick={close}>Закрыть</button></div>
  {#if message}<p role="status">{message}</p>{/if}
  {#if !finished&&pair}
    <p>{pair.tracker} · Проект {pair.project_id} · Пространство {pair.space_id}</p>
    {#if task}
      <h2>{task.task.task_key} · {task.task.title}</h2>
      {#if task.intent==='unlink'}
        <p>{task.link?.title} · v{task.link?.revision}</p>
        <button disabled={busy} onclick={()=>run(decide)}>Снять связь</button>
      {:else}
        <label>Страница
          <select value={pageId} onchange={e=>{pageId=e.currentTarget.value;rev=choices.find(p=>p.id===pageId)?.revision??0}}>
            <option value="">Выберите страницу</option>
            {#each choices as item}<option value={item.id}>{item.title} · v{item.revision}</option>{/each}
          </select>
        </label>
        <label>Версия
          <select bind:value={mode}><option value="pinned">Точная ревизия</option><option value="live">Всегда актуальная</option></select>
        </label>
        {#if selected&&mode==='pinned'}
          <label>Номер ревизии<input type="number" min="1" max={selected.revision} bind:value={rev}/></label>
        {/if}
        <button class="primary" disabled={busy||!selected||mode==='pinned'&&(!Number.isInteger(rev)||rev<1||rev>selected.revision)}
          onclick={()=>run(decide)}>Привязать страницу</button>
      {/if}
    {:else if !handoff}
      {#if pending}
        <h2>{pair.login} ↔ {pending.username}</h2>
        <p>Проверьте обе учётные записи. Срок связи — 29 дней.</p>
        <button class="primary" disabled={busy} onclick={()=>run(confirm)}>Подтвердить аккаунты</button>
      {:else if pair.remote}
        <p>{pair.login} ↔ {pair.remote}</p>
        <button disabled={busy} onclick={()=>run(revoke)}>Отозвать связь</button>
      {:else}
        <form onsubmit={e=>{e.preventDefault();void run(inspect)}}>
          <label>Одноразовый код из POTaskUHA<input type="password" autocomplete="off" bind:value={code}/></label>
          <button class="primary" disabled={busy||!code.trim()}>Проверить аккаунты</button>
        </form>
      {/if}
    {/if}
  {/if}
</dialog>
<style>
  dialog{width:min(480px,95vw);padding:24px;border:1px solid #c9dcd4;color:inherit;border-radius:16px;box-shadow:0 12px 64px #0f332832;overflow-wrap:anywhere}
  dialog::backdrop{background:#102e2944}
  .bar{margin-bottom:20px}
  label{display:block;margin:14px 0}
  select,input{display:block;width:100%;margin-top:5px;border:1px solid #ccdcd5;border-radius:8px;padding:10px}
  p{font-size:14px;color:#49675d}
</style>
