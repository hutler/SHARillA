<script lang="ts">
  import type {Space,Entry} from './library'
  import {trail} from './library'
  type User={login:string,kind:'member'|'operator',enabled:boolean}
  type Admin={
    users:User[]
    groups:{name:string,permission:string}[]
    memberships:{login:string,team:string}[]
    grants:{login:string,page:string,revision:number,until:number}[]
    audit:{at:number,actor:string,action:string,target:string,detail:string}[]
  }
  let {pages,spaces,api,close}:{pages:Entry[],spaces:Space[],api:(path:string,method?:string,data?:object)=>Promise<any>,close:()=>void}=$props()
  const path='/api/v1/admin'
  let data=$state<Admin>(), busy=$state(false), message=$state(''),error=$state('')
  let tab=$state('Люди'), name=$state(''),password=$state(''),kind=$state('member')
  let team=$state(''),permission=$state('reader'),selectedTeam=$state(''),member=$state('')
  let operator=$state(''), doc=$state(''), minutes=$state(15), reset=$state(''),replacement=$state('')
  let index=$derived(new Map(pages.map(e=>[e.id,e])))
  function pathName(p:Entry){
    return [spaces.find(s=>s.id===p.space_id)?.title,...trail(index,p.id).map(t=>t.title)].join(' / ')
  }
  let entry=$derived(pages.find(p=>p.id===doc))
  let members=$derived(data?.users.filter(u=>u.kind==='member'&&u.enabled)??[])
  let operators=$derived(data?.users.filter(u=>u.kind==='operator'&&u.enabled)??[])
  const verbs:Record<string,string>={
    create_space:'Новое пространство',settings:'Настройки пространства',policy:'Доступ к странице',
    move:'Перенос раздела',archive:'В архив',restore:'Восстановление',account:'Новый пользователь',group:'Новая группа',join:'Добавление в группу',
    leave:'Исключение из группы',grant:'Временный доступ',revoke:'Отзыв доступа',read:'Чтение оператором',restore_revision:'Восстановление ревизии',snippet:'Фрагмент для оператора',
    publish:'Публикация',password:'Смена пароля',enable:'Разблокировка',disable:'Блокировка'}
  function when(time:number){return new Date(time*1000).toLocaleString('ru-RU')}
  function pageName(id:string){return pages.find(p=>p.id===id)?.title??id}
  async function send(command?:object,ok=''){
    if(busy)return
    busy=true;error='';message=''
    try{
      if(command)await api(path,'POST',command)
      data=await api(path)
      message=ok
      if(command){name='';team='';reset='';operator='';doc='';member='';selectedTeam=''}
    }catch(e){error=e instanceof Error?e.message:'Сбой соединения'}
    finally{password='';replacement='';busy=false}
  }
  import {onMount} from 'svelte'
  onMount(()=>{void send()})
</script>
<div class="panel">
  <div class="bar"><h1>Управление доступом</h1>
    <button disabled={busy} onclick={close}>К страницам</button>
  </div>
  <div class="tabs">
    {#each ['Люди','Группы','Временный доступ','Журнал'] as label}
      <button class:current={tab===label} disabled={busy} onclick={()=>{tab=label;message='';password='';reset='';replacement='';void send()}}>{label}</button>
    {/each}
  </div>
  {#if error}<p role="alert">{error}</p>{/if}
  {#if message}<p role="status">{message}</p>{/if}
  {#if data}
    {#if tab==='Люди'}
      <p>Участники получают права через группы. Оператор видит состояние службы. Чтение отдельной ревизии ему выдаёт владелец на ограниченное время.</p>
      <form onsubmit={e=>{e.preventDefault();void send({action:'account',login:name,password,kind},'Пользователь создан')}}>
        <label>Логин<input required autocomplete="off" placeholder="anna" minlength="2" maxlength="48" pattern="[a-zA-Z0-9._\-]+" bind:value={name}/></label>
        <label>Пароль<input required type="password" minlength="12" maxlength="128" placeholder="От 12 символов" autocomplete="new-password" bind:value={password}/></label>
        <label>Роль<select bind:value={kind}><option value="member">Участник</option><option value="operator">Оператор</option></select></label>
        <button class="primary" disabled={busy}>Создать аккаунт</button>
      </form>
      {#each data.users as u (u.login)}
        <div class="row"><div><strong>{u.login}</strong> · {u.kind==='member'?'Участник':'Оператор'}{!u.enabled?' · Заблокирован':''}</div>
          <div class="buttons"><button disabled={busy} onclick={()=>{replacement='';reset=reset===u.login?'':u.login}}>Сменить пароль</button>
            <button disabled={busy} onclick={()=>send({action:'enabled',login:u.login,enabled:!u.enabled},u.enabled?'Аккаунт заблокирован':'Аккаунт разблокирован')}>{u.enabled?'Заблокировать':'Разблокировать'}</button>
          </div>
        </div>
        {#if reset===u.login}
          <form onsubmit={e=>{e.preventDefault();void send({action:'password',login:u.login,password:replacement},'Пароль обновлён. Активные сеансы завершены.')}}>
            <label>Новый пароль<input type="password" autocomplete="new-password" minlength="12" maxlength="128" required bind:value={replacement}/></label>
            <button disabled={busy}>Обновить пароль</button>
          </form>
        {/if}
      {:else}<p>Локальных пользователей пока нет.</p>{/each}
    {:else if tab==='Группы'}
      <p>Задайте права группы здесь, а её доступ к материалам — в настройках пространства и страниц. Для редактирования нужна группа, допущенная на всём пути к странице.</p>
      <form onsubmit={e=>{e.preventDefault();void send({action:'group',name:team,permission},'Группа создана')}}>
        <label>Название группы<input required maxlength="64" bind:value={team}/></label>
        <label>Права<select bind:value={permission}><option value="reader">Чтение</option><option value="editor">Редактирование</option></select></label>
        <button class="primary" disabled={busy}>Создать группу</button>
      </form>
      {#if data.groups.length&&members.length}
        <form onsubmit={e=>{e.preventDefault();void send({action:'membership',login:member,team:selectedTeam,add:true},'Участник добавлен')}}>
          <label>Участник<select required bind:value={member}><option value="">Выберите логин</option>{#each members as u}<option value={u.login}>{u.login}</option>{/each}</select></label>
          <label>Группа<select required bind:value={selectedTeam}><option value="">Выберите группу</option>{#each data.groups as g}<option value={g.name}>{g.name}</option>{/each}</select></label>
          <button disabled={busy||data.memberships.some(m=>m.login===member&&m.team===selectedTeam)}>Добавить в группу</button>
        </form>
      {/if}
      {#each data.groups as g}
        <h3>{g.name} · {g.permission==='reader'?'Чтение':'Редактирование'}</h3>
        {#each data.memberships.filter(m=>m.team===g.name) as m}
          <div class="row"><strong>{m.login}</strong><button disabled={busy} onclick={()=>send({action:'membership',login:m.login,team:g.name,add:false},'Участник исключён')}>Исключить</button></div>
        {:else}<p>В группе пока нет участников.</p>{/each}
      {/each}
    {:else if tab==='Временный доступ'}
      <p>Оператор сможет прочитать только выбранную ревизию. При новой публикации разрешение перестанет действовать. История и экспорт останутся закрыты.</p>
      {#if operators.length&&pages.length}
        <form onsubmit={e=>{e.preventDefault();if(entry)void send({action:'grant',login:operator,page:doc,revision:entry.revision,seconds:minutes*60},'Доступ выдан')}}>
          <label>Оператор<select required bind:value={operator}><option value="">Выберите логин</option>{#each operators as u}<option value={u.login}>{u.login}</option>{/each}</select></label>
          <label>Страница<select required bind:value={doc}><option value="">Выберите страницу</option>{#each pages as p}<option value={p.id}>{pathName(p)} · v{p.revision}</option>{/each}</select></label>
          <label>Минуты<input type="number" min="1" max="1440" step="1" required bind:value={minutes}/></label>
          <button class="primary" disabled={busy}>Выдать доступ</button>
        </form>
      {:else}<p>Для выдачи доступа нужны активный оператор и опубликованная страница.</p>{/if}
      {#each data.grants as g}
        <div class="row"><div><strong>{g.login}</strong> · {pageName(g.page)} · v{g.revision}<br/>До {when(g.until)}</div>
          <button disabled={busy} onclick={()=>send({action:'revoke',login:g.login,page:g.page},'Доступ отозван')}>Отозвать</button></div>
      {:else}<p>Действующих разрешений нет.</p>{/each}
    {:else}
      <div class="bar"><span>Последние 100 действий</span><button disabled={busy} onclick={()=>send()}>Обновить</button></div>
      {#each data.audit as event}
        <div class="event">
          <small>{when(event.at)} · {event.actor}</small>
          <div><strong>{verbs[event.action]??event.action}</strong> · {pageName(event.target)}
            {#if event.action==='grant'}
              {@const [id,revision,,until]=event.detail.split(' ')}
              · {pageName(id)} {revision} до {when(Number(until))}
            {:else if event.detail}
              · {event.detail}
            {/if}
          </div>
        </div>
      {:else}<p>Журнал пока пуст.</p>{/each}
    {/if}
  {:else if busy}<p>Загрузка…</p>{/if}
</div>

<style>
  .panel h1{font-size:clamp(23px,3vw,32px);color:#192f2c}
  .tabs,.buttons,.row,form{display:flex;flex-wrap:wrap;gap:8px;align-items:center}
  .tabs{border-bottom:1px solid #d5dfdd;padding-bottom:14px}
  .tabs button{border-color:transparent}
  .row,.event{padding:14px 0;border-bottom:1px solid #e6edeb;justify-content:space-between}
  .panel p,small{color:#516964}
  .panel p[role=alert]{color:#a53621}
  .panel p[role=status]{color:#166552;background:#e6f4ed;padding:8px 12px;border-radius:8px}
  form{padding:16px;background:#f3f7f5;border-radius:12px;align-items:flex-end;margin-bottom:16px}
  label{flex:1 1 124px;min-width:0}
  input,select{display:block;width:100%;margin:4px 0 0;height:42px}
  select{font:inherit;border:1px solid #d5dfdd;border-radius:8px;background:white;color:#192f2c;padding:0 6px}
  .row>div{min-width:0}
</style>
