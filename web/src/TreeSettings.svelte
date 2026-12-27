<script lang="ts">
  import {trail,audience} from './library'
  import type {Library,Entry,Space,Rule,Mode,Archived} from './library'
  type Delta={id:string,before:Rule,after:Rule,old_manager:string|null,new_manager:string|null,archived:boolean}
  type Preview={count:number,confirm:string,changes:Delta[],operator_grants:number}
  let {mode,lib,space,item,api,done,cancel}:{
    mode:Mode,lib:Library,space?:Space,item?:Entry,
    api:(path:string,method?:string,data?:object)=>Promise<any>,
    done:(spaceId?:string,pageId?:string)=>Promise<void>,cancel:()=>void
  }=$props()
  const labels={create:'Новое пространство',space:'Настройки пространства',page:'Доступ к странице',move:'Перенос раздела',archive:'Архив'}
  let title=$state(''),manager=$state(''),all=$state(false),groups=$state<string[]>([]),psina=$state(false)
  let inherited=$state(false),destination=$state(''),parent=$state('')
  let busy=$state(false),error=$state(''),preview=$state<Preview|null>(null),confirmArchive=$state(false)
  const pages=$derived(new Map(lib.pages.map(p=>[p.id,p])))
  let target=$derived(lib.spaces.find(s=>s.id===destination))
  const options=$derived(lib.pages.filter(p=>p.space_id===destination&&!trail(pages,p.id).some(t=>t.id===item?.id)))
  const selected=$derived<Rule>({groups:all?null:groups,psina})
  const inheritedRule=$derived(item?.parent_id?pages.get(item.parent_id)?.effective:space?.policy)
  function setup(){
    title=mode==='create'?'':space?.title??''
    manager=space?.manager??''
    destination=space?.id??''
    const rule=mode==='page'?item?.policy:space?.policy
    inherited=mode==='page'&&!rule
    all=rule?.groups===null
    groups=rule?.groups?.slice()??[]
    psina=rule?.psina??false
  }
  import {untrack} from 'svelte'
  untrack(setup)
  async function submit(action:'save'|'archive'|'restore'='save',restore?:Archived){
    if(busy)return
    busy=true;error=''
    try{
      const change=(data:object)=>api('/api/v1/tree','POST',data)
      const stamp=space?.stamp
      if((mode==='page'||mode==='move')&&(!item||item.space_id!==space?.id))throw Error('Выберите страницу заново.')
      if(action==='restore'&&restore){
        await change({action:'archive',space_id:restore.space_id,id:restore.id,stamp:restore.stamp,archived:false})
        await done(restore.space_id,restore.id)
      }else if(action==='archive'){
        await change({action:'archive',space_id:space?.id,id:mode==='page'?item?.id:null,stamp,archived:true})
        await done(mode==='page'?space?.id:undefined)
      }else if(mode==='create'){
        const result=await change({action:'create_space',title})
        await done(result.space_id)
      }else if(mode==='space'){
        await change({action:'settings',space_id:space?.id,title,stamp,manager,policy:selected})
        await done(space?.id,item?.id)
      }else if(mode==='page'){
        await change({action:'policy',id:item?.id,stamp,rule:inherited?null:selected})
        await done(space?.id,item?.id)
      }else if(mode==='move'){
        const result=await change({action:'move',id:item?.id,stamp,space_id:destination,parent_id:parent||null,confirm:preview?.confirm})
        if(result.applied)await done(destination,item?.id)
        else preview=result
      }
    }catch(e){preview=null;error=e instanceof Error?e.message:'Сбой соединения'}
    finally{busy=false}
  }
</script>

<div class="settings">
  <div class="bar"><span>{space?.title??'База знаний'}</span><button disabled={busy} onclick={cancel}>Закрыть</button></div>
  <h1>{labels[mode]}</h1>
  {#if mode==='page'||mode==='move'}<h2>{item?.title}</h2>{/if}
  {#if error}<p role="alert">{error}</p>{/if}
  {#if mode==='archive'}
    <p>Восстановление вернёт раздел с дочерними страницами и сохранёнными ограничениями.</p>
    {#each lib.archived as a}
      <div class="archiveRow">
        <div><small>{a.id?lib.spaces.find(s=>s.id===a.space_id)?.title:'Пространство'}</small><br/><strong>{a.title}</strong></div>
        <button disabled={busy} onclick={()=>submit('restore',a)}>Восстановить</button>
      </div>
    {:else}<p>Архив пуст.</p>{/each}
  {:else if mode==='move'}
    {#if !preview}
      <label>Куда перенести
        <select bind:value={destination} onchange={()=>parent=''}>
          {#each lib.spaces.filter(s=>s.manage&&(lib.role==='owner'||s.id===space?.id)) as s}
            <option value={s.id}>{s.title}</option>
          {/each}
        </select>
      </label>
      <label>Родительская страница
        <select bind:value={parent}>
          <option value="">В корень пространства</option>
          {#each options as p}
            <option value={p.id}>{trail(pages,p.id).map(t=>t.title).join(' / ')}</option>
          {/each}
        </select>
      </label>
      <p>Все вложенные страницы переедут вместе с разделом. Ссылки по ID и история сохранятся.</p>
      <button class="primary" disabled={busy||(destination===space?.id&&parent===(item?.parent_id??''))} onclick={()=>submit()}>Проверить перенос</button>
    {:else}
      <h3>Изменения доступа</h3>
      <p>Назначение — {target?.title}{parent?' / '+trail(pages,parent).map(p=>p.title).join(' / '):''}. Всего страниц — {preview.count}. Временных разрешений к отзыву — {preview.operator_grants}.</p>
      <p>Новые читатели из локальных групп увидят и предыдущие ревизии.</p>
      {#each preview.changes as delta}
        <div class="delta">
          <strong>{pages.get(delta.id)?.title??'Архивная страница'}</strong>
          <div>Было — {audience(delta.before)}{delta.old_manager?' · владелец '+delta.old_manager:''}</div>
          <div>Станет — {audience(delta.after)}{delta.new_manager?' · владелец '+delta.new_manager:''}</div>
        </div>
      {/each}
      <div class="bar">
        <button disabled={busy} onclick={()=>preview=null}>Изменить назначение</button>
        <button class="primary" disabled={busy} onclick={()=>submit()}>Подтвердить перенос</button>
      </div>
    {/if}
  {:else}
    <form onsubmit={e=>{e.preventDefault();void submit()}}>
      {#if mode!=='page'&&lib.role==='owner'}
        <label>Название пространства<input required bind:value={title} maxlength="100" placeholder="Например, Разработка"/></label>
      {/if}
      {#if mode==='create'}
        <p>Новое пространство увидите только вы. Группы и владельца можно назначить в настройках пространства.</p>
      {:else}
        {#if mode==='space'&&lib.role==='owner'}
          <label>Владелец пространства
            <select bind:value={manager}>
              <option value="">Только владелец базы</option>
              {#each lib.members??[] as login}<option value={login}>{login}</option>{/each}
            </select>
          </label>
          <p>Назначенный участник сможет управлять всеми страницами и правами в этом пространстве.</p>
        {/if}
        {#if mode==='page'}
          <div class="delta">
            <div>От родителя — {audience(inheritedRule)}</div>
            <div>Сейчас — {audience(item?.effective)}</div>
          </div>
          <label class="choice"><input type="checkbox" bind:checked={inherited}/>Наследовать доступ родителя</label>
        {/if}
        {#if !inherited}
          <fieldset>
            <legend>Аудитория</legend>
            <label class="choice"><input type="checkbox" bind:checked={all}/>Все группы, включая будущие</label>
            {#if !all}
              {#each Object.entries(lib.teams??{}) as [name,permission]}
                <label class="choice"><input type="checkbox" value={name} bind:group={groups}/>{name} · {permission==='editor'?'редактирование':'чтение'}</label>
              {:else}<p>Владелец базы может создать группы в разделе «Управление доступом».</p>{/each}
            {/if}
            <label class="choice"><input type="checkbox" bind:checked={psina}/>Привязанный читатель PSina</label>
          </fieldset>
        {/if}
        <p>Ограничения родителей действуют на весь раздел. Владельцы сохраняют доступ. Изменение прав затрагивает историю и отзывает временные разрешения в этой ветке.</p>
      {/if}
      <button disabled={busy} class="primary">{mode==='create'?'Создать пространство':'Сохранить настройки'}</button>
    </form>
    {#if mode!=='create'}
      <div class="danger">
        {#if confirmArchive}
          <p>Убрать {mode==='page'?'раздел':'пространство'} со всеми страницами в архив? Чтение будет закрыто до восстановления.</p>
          <button disabled={busy} onclick={()=>confirmArchive=false}>Отмена</button>
          <button disabled={busy} onclick={()=>submit('archive')}>Подтвердить архивацию</button>
        {:else}
          <button disabled={busy} onclick={()=>confirmArchive=true}>В архив</button>
        {/if}
      </div>
    {/if}
  {/if}
</div>
<style>
  .settings{max-width:680px;margin:auto}
  h1{font-size:30px}
  select{display:block;width:100%;margin:8px 0 16px}
  p,small{color:#516964}
  p[role=alert]{color:#a53621}
  fieldset{border:1px solid #d5dfdd;border-radius:12px;padding:12px 18px;min-width:0}
  .choice{display:flex;align-items:center;gap:10px;font-size:16px;margin:9px 0;color:#192f2c}
  .choice input{margin:0;width:17px;height:17px;accent-color:#166552;flex-shrink:0}
  .archiveRow{display:flex;gap:8px;align-items:center;justify-content:space-between;border-top:1px solid #d5dfdd;padding:12px 0}
  .delta{border-left:3px solid #1b7c61;background:#f2f7f5;padding:12px 16px;margin-bottom:16px}
  .danger{border-top:1px solid #e0e9e6;margin-top:24px;padding-top:16px}
  .danger button{color:#a3371c}
</style>
