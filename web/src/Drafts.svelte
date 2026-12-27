<script lang="ts">
  import {onMount} from 'svelte'
  import type {Draft,Api} from './editing'
  import type {Space} from './library'
  let {api,resume,close,spaces,busy}:{
    api:Api,resume:(id:string)=>void,close:()=>void,spaces:Space[],busy:boolean
  }=$props()
  let rows=$state<Draft[]>(),message=$state(''),removing=$state(''),waiting=$state(false)
  const endpoint='/api/v1/drafts'
  async function load(){
    try{rows=await api(endpoint)}catch{message='Список недоступен.'}
  }
  onMount(()=>{void load()})
  async function discard(d:Draft){
    waiting=true;message=''
    try{
      await api(endpoint+'/'+d.id+'?version='+d.version,'DELETE')
      await load()
    }catch{message='Черновик изменился или недоступен. Обновите список.'}
    finally{removing='';waiting=false}
  }
</script>

<div class="bar"><span>Видны только вам</span><button onclick={close}>Закрыть</button></div>
<h1>Мои черновики</h1>
{#if message}<p role="alert">{message}</p>{/if}
{#if rows}
  {#each rows as d (d.id)}
    <div class="draft">
      <div>
        <strong>{d.title||'Без названия'}</strong>
        <div class="caption">{spaces.find(s=>s.id===d.space_id)?.title} · {d.section_id?'Раздел':d.page_id?'Правка':'Новая страница'}
        {d.base_revision?' · v'+d.base_revision:''} · {new Date(d.updated*1000).toLocaleString('ru-RU')}</div>
      </div>
      <div class="tools">
        {#if removing===d.id}
          <button onclick={()=>removing=''}>Отмена</button>
          <button disabled={busy||waiting} onclick={()=>discard(d)}>Удалить навсегда</button>
        {:else}
          <button disabled={busy||waiting} onclick={()=>removing=d.id}>Удалить</button>
          <button class="primary" disabled={busy||waiting} onclick={()=>resume(d.id)}>Продолжить</button>
        {/if}
      </div>
    </div>
  {:else}
    <p>Пока нет черновиков. Начните редактировать страницу, и изменения сохранятся здесь до публикации.</p>
  {/each}
{/if}
<style>
  .draft{display:flex;flex-wrap:wrap;align-items:center;justify-content:space-between;gap:12px;padding:20px 0;border-top:1px solid #d5dfdd}
  .draft>div:first-child{min-width:0;flex:1 1 260px}
  .caption{margin-top:5px}
</style>
