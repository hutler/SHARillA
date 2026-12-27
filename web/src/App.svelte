<script lang="ts">
  import {onMount} from 'svelte'
  import Access from './Access.svelte'
  import MarkdownIt from 'markdown-it'
  const md = new MarkdownIt({html:false}).disable('image')
  type Entry={id:string,title:string,revision:number}
  type Page=Entry & {body:string}
  let pages=$state<Entry[]>([]), page=$state<Page|null>(null)
  let key=$state(''), secret=$state(''), error=$state(''), search=$state('')
  let write=$state(false), enabled=$state(false), signed=$state(false), busy=$state(false)
  let edit=$state(false), preview=$state(false), title=$state(''), body=$state('')
  let visible=$derived(pages.filter(p=>p.title.toLowerCase().includes(search.toLowerCase())))
  let local=$state(false), login=$state(''), role=$state(''), display=$state(''), full=$state(false)
  let canHistory=$state(false), panel=$state(false), versions=$state<Entry[]>([]), historyOpen=$state(false)
  let diagnostics=$state<{version:string,sqlite:string,psina:boolean}|null>(null)
  const endpoint='/api/v1/pages'

  function clear(){
    role='';display='';full=false;canHistory=false;panel=false;versions=[];historyOpen=false;login='';diagnostics=null
    signed=false; key=''; secret=''; pages=[]; page=null; edit=false; body=''; title=''; search=''; write=false
    sessionStorage.removeItem('proof')
  }
  async function api(path:string,method='GET',data?:object){
    const res=await fetch(path,{method,headers:{
      ...(key?{Authorization:'Bearer '+key}:{}),
      ...(data?{'Content-Type':'application/json'}:{})},body:data?JSON.stringify(data):undefined})
    if(res.status===401){clear();throw Error('Доступ закрыт. Проверьте данные для входа.')}
    if(res.status===409&&path==='/api/v1/admin')throw Error('Проверьте уникальность имени и актуальность выбранной ревизии.')
    if(res.status===429)throw Error('Слишком много попыток. Попробуйте позже.')
    if(res.status===404)throw Error('Страница недоступна.')
    if(res.status===409)throw Error('Страница уже изменилась. Скопируйте свой текст и откройте последнюю версию.')
    if(!res.ok)throw Error(res.status===413?'Текст слишком большой. Ограничение запроса — 1 МБ.':'Запрос отклонён. Проверьте настройки и доступность службы.')
    return res.status===204?null:res.json()
  }
  async function run(fn:()=>Promise<void>){
    if(busy)return
    error='';busy=true
    try{await fn()}catch(e){error=e instanceof Error?e.message:'Ошибка соединения'}finally{busy=false}
  }
  function showList(data:{pages:Entry[],login:string,role:string,full:boolean,write:boolean,history:boolean}){
    pages=data.pages;write=data.write;role=data.role;full=data.full;canHistory=data.history;signed=true
    display=role==='owner'?'Локальный владелец':role==='psina'?'PSina · Чтение':
      data.login+' · '+(role==='operator'?'Оператор':write?'Редактирование':full?'Чтение':'Участник')
  }
  async function open(id?:string){
    page=null;versions=[];historyOpen=false
    if(id)page=await api(endpoint+'/'+id)
  }
  async function load(id?:string){
    showList(await api(endpoint))
    await open(pages.find(p=>p.id===id)?.id??pages[0]?.id)
    if(role==='operator')diagnostics=await api('/api/v1/diagnostics')
  }
  async function refresh(){
    try{
      const data=await api(endpoint)
      const lost=page&&!data.pages.some((p:Entry)=>p.id===page?.id&&(role!=='operator'||p.revision===page?.revision))
      const lostWrite=write&&!data.write
      showList(data)
      if(lost||lostWrite){
        edit=false;body='';title='';search='';versions=[];historyOpen=false
        page=null;error='Права доступа изменились.'
      }
    }catch(e){clear();throw e}
  }
  async function enter(){
    const value=secret;secret=''
    key=local?(await api('/auth/local','POST',{login,password:value})).session:value.trim()
    await load()
  }
  async function exportPage(){
    if(!page)return
    const r=await fetch(endpoint+'/'+page.id+'/export',{headers:{Authorization:'Bearer '+key}})
    if(!r.ok){await refresh();throw Error('Экспорт недоступен.')}
    const a=document.createElement('a')
    a.href=URL.createObjectURL(await r.blob());a.download='page-'+page.id+'.md'
    a.click();setTimeout(()=>URL.revokeObjectURL(a.href),1000)
  }
  async function showHistory(){
    if(!page)return
    versions=await api(endpoint+'/'+page.id+'/history')
    historyOpen=true
  }
  async function viaPsina(){
    const attempt=await api('/auth/psina/start','POST')
    sessionStorage.setItem('proof',attempt.proof)
    location.assign(attempt.url)
  }
  async function boot(){
    const callback=location.pathname==='/callback'
    const params=new URLSearchParams(location.search)
    if(callback)history.replaceState(null,'','/')
    enabled=(await api('/healthz')).psina
    if(callback){
      const proof=sessionStorage.getItem('proof')
      sessionStorage.removeItem('proof')
      if(!proof||params.size!==3||!['code','state','iss'].every(k=>params.has(k)))throw Error('Вход через PSina отменён.')
      key=(await api('/auth/psina/finish','POST',{...Object.fromEntries(params),proof})).session
      await load()
    }
  }
  function begin(create=false){
    versions=[];historyOpen=false
    if(create)page=null
    title=page?.title??'';body=page?.body??'';preview=false;edit=true;error=''
  }
  async function save(){
    const saved=await api(page?endpoint+'/'+page.id:endpoint,page?'PUT':'POST',{title,body,base_revision:page?.revision??0})
    edit=false;search='';page=saved
    pages=[{id:saved.id,title:saved.title,revision:saved.revision},...pages.filter(p=>p.id!==saved.id)]
  }
  onMount(()=>{
    void run(boot)
    const timer=setInterval(()=>{
      if(signed&&role!=='owner'&&!busy){
        busy=true
        void refresh().catch(()=>{error='Сеанс завершён. Войдите заново.'}).finally(()=>{busy=false})
      }
    },5000)
    return ()=>clearInterval(timer)
  })
</script>
{#snippet brand()}
  <div class="brand"><svg aria-hidden="true" width="32" height="32" viewBox="0 0 32 32" fill="none">
    <rect width="32" height="32" rx="9" fill="#166552"/><path d="M7 9h4l5 3 5-3h4v14h-4l-5 2-5-2H7zM16 12v13" stroke="white" stroke-width="1.8" stroke-linejoin="round"/>
  </svg>SHARillA</div>
{/snippet}
{#if !signed}
  <main class="welcome">
    <section>
      {@render brand()}
      <h1>База знаний</h1>
      <div class="switcher">
        <button class:current={!local} disabled={busy} onclick={()=>{local=false;secret='';error=''}}>Владелец</button>
        <button class:current={local} disabled={busy} onclick={()=>{local=true;secret='';error=''}}>По логину</button>
      </div>
      <form onsubmit={e=>{e.preventDefault();void run(enter)}}>
        {#if local}
          <label for="login">Логин</label><input id="login" required autocomplete="username" bind:value={login}/>
        {/if}
        <label for="key">{local?'Пароль':'Ключ локального владельца'}</label>
        <input id="key" type="password" bind:value={secret} autocomplete={local?'current-password':'off'} required placeholder={local?'Введите пароль':'Введите ключ'} />
        <button class="primary" disabled={busy}>Войти</button>
      </form>
      {#if enabled}<button disabled={busy} onclick={()=>run(viaPsina)}>Войти через PSina</button>{/if}
      {#if error}<p role="alert">{error}</p>{/if}
    </section>
  </main>
{:else}
  <div class="shell">
    <aside>
      {@render brand()}
      {#if role==='owner'}
        <button class:current={panel} disabled={busy||edit} onclick={()=>run(async()=>{panel=!panel; if(!panel)await load(page?.id);else showList(await api(endpoint))})}>Управление доступом</button>
      {/if}
      <input type="search" aria-label="Поиск по названию" placeholder="Найти по названию" bind:value={search}/>
      <div class="caption">Страницы · {visible.length}</div>
      <nav>
        {#each visible as item (item.id)}
          <button class:current={page?.id===item.id} disabled={busy||edit} onclick={()=>run(async()=>{panel=false;await open(item.id)})}>{item.title}</button>
        {/each}
        {#if search&&!visible.length}<p>Ничего не найдено</p>{/if}
      </nav>
      {#if write}<button class="primary" disabled={busy||edit} onclick={()=>{panel=false;begin(true)}}>＋ Новая страница</button>{/if}
    </aside>
    <main>
      <header><span>{display}</span><div class="tools">{#if role!=='owner'}<button disabled={busy||edit} onclick={()=>run(()=>load(page?.id))}>Обновить</button>{/if}
        <button disabled={busy} onclick={()=>run(async()=>{try{await api('/auth/logout','POST')}finally{clear()}})}>Выйти</button></div>
      </header>
      <section>
        {#if error}<p role="alert">{error}</p>{/if}
        {#if role==='operator'&&diagnostics}
          <p class="diagnostics">Служба работает · SHARillA {diagnostics.version} · SQLite {diagnostics.sqlite} · PSina {diagnostics.psina?'настроена':'отключена'}</p>
        {/if}
        {#if panel&&role==='owner'}
          <Access {pages} {api} close={()=>run(async()=>{panel=false;await load(page?.id)})}/>
        {:else if edit}
          <div class="bar"><span>Markdown</span><button onclick={()=>preview=!preview}>{preview?'К тексту':'Предпросмотр'}</button></div>
          <input class="title" placeholder="Название страницы" aria-label="Название страницы" maxlength="180" bind:value={title}/>
          {#if preview}<article>{@html md.render(body)}</article>
          {:else}<textarea bind:value={body} placeholder="Начните писать…" aria-label="Текст страницы"></textarea>{/if}
          <div class="bar"><button disabled={busy} onclick={()=>run(async()=>{edit=false;await load(page?.id)})}>Отмена</button>
          <button class="primary" disabled={!title.trim()||busy} onclick={()=>run(save)}>Сохранить</button></div>
        {:else if page}
          <div class="bar"><span>Ревизия {page.revision}</span>
          <div class="tools">
          {#if canHistory}
            <button disabled={busy} onclick={()=>run(showHistory)}>История</button>
            {#if !historyOpen}<button disabled={busy} onclick={()=>run(exportPage)}>Скачать .md</button>{/if}
          {/if}
          {#if write&&!historyOpen}<button disabled={busy} onclick={()=>begin()}>Редактировать</button>{/if}</div></div>
          {#if historyOpen}
            <div class="versions">
              <div class="bar">История страницы<button disabled={busy} onclick={()=>run(()=>open(page?.id))}>К текущей версии</button></div>
              {#each versions as v}
                <button class:current={v.revision===page.revision} disabled={busy} onclick={()=>run(async()=>{page=await api(endpoint+'/'+v.id+'/revisions/'+v.revision)})}>v{v.revision} · {v.title}</button>
              {/each}
            </div>
          {/if}
          <h1>{page.title}</h1>
          <article>{@html md.render(page.body)}</article>
        {:else}
          <h1>{pages.length?'Выберите страницу':full?'Здесь пока нет страниц':'Нет доступных страниц'}</h1>
          {#if !full}<p>{role==='operator'?'Владелец может выдать временный доступ к отдельной ревизии.':'Для доступа к страницам владелец должен добавить вас в группу.'}</p>{/if}
          {#if write}<p>Создайте первую страницу с описанием проекта или инструкцией для команды.</p>{/if}
        {/if}
      </section>
    </main>
  </div>
{/if}
