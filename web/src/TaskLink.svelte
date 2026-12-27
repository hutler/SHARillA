<script lang="ts">
  import {onMount} from 'svelte'
  import type {Api} from './editing'

  type Article={id:string,title:string,revision:number,base:number,space:string}
  type Pair={project_id:string,space_id:string,remote?:string,tracker:string}
  type Preview={task_key:string,title:string,status:string,revision:number,project_key:string}
  type Request={page_id:string,revision:number,mode:string}
  let {api,article,close}:{api:Api,article:Article,close:()=>void}=$props()
  let modal:HTMLDialogElement
  const path='/api/v1/potask'
  let pair=$state<Pair>(),key=$state(''),mode=$state('pinned')
  let card=$state<Preview>(),pending=$state<{handoff_id:string,input:Request}>()
  let busy=$state(false),message=$state(''),saved=$state(false),retry=$state(false)
  let requestId='',last=''
  const historical=$derived(article.base!==article.revision)
  const call=(data:object,id?:string)=>api(path,'POST',data,undefined,id)

  async function run(work:()=>Promise<void>){
    if(busy)return
    busy=true;message=''
    try{await work()}
    catch(e){
      card=undefined
      const denied=e instanceof Error&&'status' in e&&Number(e.status)<500
      if(denied)retry=false
      message=retry?'Сервер не подтвердил результат. Повторите подтверждение.':
        denied?e.message:'Связь с задачей недоступна.'
    }finally{busy=false}
  }
  async function lookup(){
    if(!pair)return
    const input={page_id:article.id,revision:article.revision,mode}
    const data={action:'from_page',project_id:pair.project_id,task_key:key.trim(),
      base_revision:article.base,...input}
    const payload=JSON.stringify(data)
    if(last!==payload){requestId=crypto.randomUUID();last=payload}
    const reply=await call(data,requestId)
    pending={handoff_id:reply.handoff_id,input}
    card=reply.task
  }
  function reset(){
    pending=undefined;card=undefined;retry=false;message='';last=''
  }
  async function submit(){
    if(!pending)return
    retry=true;card=undefined
    await call({action:'decide',handoff_id:pending.handoff_id,...pending.input})
    reset();saved=true
    message='Страница привязана к задаче.'
  }
  async function refresh(){
    if(!pending)return
    const reply=await call({action:'review',handoff_id:pending.handoff_id})
    card=reply.task
  }
  onMount(()=>{
    modal.showModal()
    void run(async()=>{pair=await call({action:'status'})})
    const timer=setInterval(()=>{if(card&&!busy)void run(refresh)},5000)
    return ()=>clearInterval(timer)
  })
</script>

<dialog bind:this={modal} oncancel={close} aria-label="Привязка задачи">
  <div class="bar"><strong>Связать с задачей</strong><button onclick={close}>Закрыть</button></div>
  {#if message}<p role="status">{message}</p>{/if}
  {#if pair&&!saved}
    {#if !pair.remote}
      <p>Откройте POTaskUHA в боковой панели и свяжите аккаунты.</p>
    {:else if pair.space_id!==article.space}
      <p>У этого пространства нет подключённого проекта.</p>
    {:else if pending}
      {#if card}
        <h2>{card.task_key} · {card.title}</h2>
        <p>{card.project_key} · {card.status} · Ревизия задачи {card.revision}</p>
        <p>{article.title} · {mode==='live'?'Всегда актуальная версия':'Точная ревизия '+article.revision}</p>
      {/if}
      <div class="bar">
        <button disabled={busy} onclick={reset}>Назад</button>
        {#if card||retry}
          <button class="primary" disabled={busy} onclick={()=>run(submit)}>{retry?'Повторить подтверждение':'Привязать задачу'}</button>
        {/if}
      </div>
    {:else}
      <p>{article.title} · v{article.revision}</p>
      <form onsubmit={e=>{e.preventDefault();void run(lookup)}}>
        <label>Проект POTaskUHA
          <input readonly value={pair.tracker+' · '+pair.project_id}/>
        </label>
        <label>Ключ задачи
          <input required maxlength="128" autocomplete="off" disabled={busy} bind:value={key}/>
        </label>
        <label>Версия страницы
          <select bind:value={mode} disabled={busy||historical}>
            <option value="pinned">Точная ревизия {article.revision}</option>
            {#if !historical}<option value="live">Всегда актуальная</option>{/if}
          </select>
        </label>
        <button class="primary" disabled={busy||!key.trim()}>Проверить задачу</button>
      </form>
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
