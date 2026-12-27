<script lang="ts">
  import {onMount} from 'svelte'
  import Difference from './Difference.svelte'
  import type {Api} from './editing'

  type Scope={link_id:string,revision:number,assignment_id:string}
  type Review={local_agent_id:string,title:string,before:string,after:string,digest:string,draft_id:string,
    smelter?:{project:string,path:string,attempt_id:string,sha256:string},
    basis:{task_id:string,task_revision:number,base_revision:number,agent_id:string}}
  let {api,scope,close}:{api:Api,scope:Scope,close:()=>void}=$props()
  const path='/api/v1/l2'
  let dialog:HTMLDialogElement
  let preview=$state<Review>(),message=$state('Проверяем права и поручение…')
  let pending=$state<{accept:boolean,draft_id:string,digest:string,key:string}>()
  let saving=$state(false),retry=$state(false),loading=false

  async function refresh(){
    if(loading||saving||pending)return
    loading=true
    try{
      const data:Review=await api(path,'POST',{action:'review',...scope})
      if(!pending){
        preview=data
        message=''
      }
    }catch{
      if(!pending){
        preview=undefined
        message='Предложение недоступно. Обновите задачу и проверьте доступ.'
      }
    }finally{loading=false}
  }
  async function decide(accept:boolean){
    if(saving)return
    if(!pending&&preview){
      pending={accept,draft_id:preview.draft_id,digest:preview.digest,key:crypto.randomUUID()}
      preview=undefined
    }
    if(!pending)return
    const {key,...data}=pending
    retry=false
    saving=true
    message='Проверяем решение…'
    try{
      const result=await api(path,'POST',{action:'decide',...data},undefined,key)
      message=result.accepted?'Опубликована ревизия '+result.revision+'.':'Правка отклонена.'
    }catch{
      retry=true
      message='Нет подтверждения решения. Повторите запрос или обновите задачу.'
    }finally{saving=false}
  }
  onMount(()=>{
    dialog.showModal()
    void refresh()
    const timer=setInterval(()=>{if(preview)void refresh()},5000)
    return ()=>clearInterval(timer)
  })
</script>
<dialog bind:this={dialog} oncancel={close} aria-label="Правка агента">
  <div class="bar"><strong>Правка агента · POTaskUHA</strong><button onclick={close}>Закрыть</button></div>
  {#if message}<p role="status">{message}</p>{/if}
  {#if preview}
    <h2>{preview.title} · v{preview.basis.base_revision}</h2>
    <p>Задача {preview.basis.task_id} · v{preview.basis.task_revision}</p>
    <p>Поручение {scope.assignment_id}</p>
    <p>Агент SHARillA {preview.local_agent_id} · Агент POTaskUHA {preview.basis.agent_id}</p>
    {#if preview.smelter}
      <p>Smelter · {preview.smelter.project} · {preview.smelter.path} · попытка {preview.smelter.attempt_id}<br/>
        SHA-256 <code>{preview.smelter.sha256}</code></p>
    {/if}
    <Difference before={preview.before} after={preview.after}/>
    <div class="bar">
      <button onclick={()=>decide(false)}>Отклонить</button>
      <button class="primary" onclick={()=>decide(true)}>Опубликовать правку</button>
    </div>
  {:else if pending&&retry}
    <button onclick={()=>pending&&decide(pending.accept)}>Повторить решение</button>
  {/if}
</dialog>
<style>
  dialog{width:min(740px,95vw);padding:24px;border:1px solid #c9dcd4;color:inherit;border-radius:16px;box-shadow:0 12px 64px #0f332832;overflow-wrap:anywhere}
  dialog::backdrop{background:#102e2944}
  p{font-size:14px;color:#49675d}
</style>
