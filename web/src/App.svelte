<script lang="ts">
  import {onMount} from 'svelte'
  import Results from './Results.svelte'
  import Access from './Access.svelte'
  import MarkdownIt from 'markdown-it'
  const md = new MarkdownIt({html:false}).disable('image')
  import type {Library,Entry,Page,Mode} from './library'
  import {trail} from './library'
  import TreeSettings from './TreeSettings.svelte'
  let copied=$state(false)
  let lib=$state<Library|null>(null), selected=$state(''), mode=$state<Mode|null>(null)
  let parent=$state(''), editStamp=$state(''), collapsed=$state<string[]>([])
  let pages=$state<Entry[]>([]), page=$state<Page|null>(null)
  let space=$derived(lib?.spaces.find(s=>s.id===selected))
  let index=$derived(new Map(pages.map(e=>[e.id,e])))
  let item=$derived(page?index.get(page.id):undefined)
  let branch=$derived(trail(index,item?.id))
  let current=$derived(pages.filter(p=>p.space_id===selected))
  let children=$derived.by(()=>{
    const map=new Map<string,Entry[]>()
    for(const entry of current){
      const key=entry.parent_id??''
      if(!map.has(key))map.set(key,[])
      map.get(key)!.push(entry)
    }
    return map
  })
  let requested:string|undefined=location.hash.match(/^#\/page\/([\w-]+)$/)?.[1]
  let key=$state(''), secret=$state(''), error=$state(''), search=$state('')
  let write=$state(false), enabled=$state(false), signed=$state(false), busy=$state(false)
  let edit=$state(false), preview=$state(false), title=$state(''), body=$state('')
  // Invalidate rendered snippets, counts and backlinks together on ACL or revision changes.
  let visibility=$derived(JSON.stringify(pages.map(e=>[e.id,e.revision,e.space_id])))
  let local=$state(false), login=$state(''), role=$state(''), display=$state(''), full=$state(false)
  let canHistory=$state(false), panel=$state(false), versions=$state<Entry[]>([]), historyOpen=$state(false)
  let diagnostics=$state<{version:string,sqlite?:string,postgres?:string,psina:boolean}|null>(null)
  const endpoint='/api/v1/pages'

  function clear(){
    role='';display='';full=false;canHistory=false;panel=false;versions=[];historyOpen=false;login='';diagnostics=null
    selected='';lib=null;mode=null;parent='';editStamp='';collapsed=[];requested=undefined;history.replaceState(null,'','/')
    signed=false; key=''; secret=''; pages=[]; page=null; edit=false; body=''; title=''; search=''; write=false
    sessionStorage.removeItem('proof')
  }
  async function api(path:string,method='GET',data?:object,signal?:AbortSignal){
    const res=await fetch(path,{method,signal,headers:{
      ...(key?{Authorization:'Bearer '+key}:{}),
      ...(data?{'Content-Type':'application/json'}:{})},body:data?JSON.stringify(data):undefined})
    signal?.throwIfAborted()
    if(res.status===401){clear();throw Error('Доступ закрыт. Проверьте данные для входа.')}
    if(res.status===409&&path==='/api/v1/tree')throw Error('Название уже занято или настройки изменились. Закройте форму и обновите список.')
    if(res.status===409&&path==='/api/v1/admin')throw Error('Проверьте уникальность имени и актуальность выбранной ревизии.')
    if(res.status===429)throw Error('Слишком много попыток. Попробуйте позже.')
    if(res.status===400&&path.startsWith('/api/v1/search'))throw Error('Введите до 12 слов и 256 символов.')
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
  function showList(data:Library){
    lib=data
    if(!data.spaces.some(s=>s.id===selected))selected=data.spaces[0]?.id??''
    pages=data.pages;write=data.write;role=data.role;full=data.full;canHistory=data.history;signed=true
    display=role==='owner'?'Локальный владелец':role==='psina'?'PSina · Чтение':
      data.login+' · '+(role==='operator'?'Оператор':write?'Редактирование':full?'Чтение':'Участник')
  }
  async function open(id?:string){
    copied=false
    page=null;versions=[];historyOpen=false;panel=false;mode=null
    if(id){
      const entry=index.get(id)
      if(!entry){history.replaceState(null,'','/');throw Error('Страница недоступна.')}
      selected=entry.space_id
      const ancestors=trail(index,entry.parent_id).map(t=>t.id)
      collapsed=collapsed.filter(p=>!ancestors.includes(p))
      page=await api(endpoint+'/'+id)
    }
    history.replaceState(null,'',id?'#/page/'+id:'/')
  }
  function visit(id:string){
    void run(async()=>{
      search=''
      showList(await api(endpoint))
      await open(id)
    })
  }
  async function load(id?:string){
    showList(await api(endpoint))
    const wanted=requested;requested=undefined
    if(role==='operator')diagnostics=await api('/api/v1/diagnostics')
    if(wanted){await open(wanted);return}
    await open(id&&index.has(id)?id:current[0]?.id)
  }
  async function choose(spaceId?:string,id?:string){
    mode=null;search='';selected=spaceId??''
    await load(id)
  }
  async function settings(next:Mode){
    const sid=selected, active=page?.id
    showList(await api(endpoint))
    if(sid!==selected||(active&&index.get(active)?.space_id!==sid)){
      await open()
      throw Error('Раздел изменился. Выберите страницу заново.')
    }
    panel=false;mode=next
  }
  async function refresh(){
    try{
      const data:Library=await api(endpoint)
      const found=data.pages.find(p=>p.id===page?.id)
      const lost=page&&(!found||(role==='operator'&&found.revision!==page.revision))
      const here=data.spaces.find(s=>s.id===selected)
      const lostWrite=edit&&!(page?found?.write:parent?data.pages.find(p=>p.id===parent)?.write:here?.write)
      const changed=here?.stamp!==space?.stamp
      const moved=found&&found.space_id!==selected
      showList(data)
      if(lost||lostWrite||moved||(changed&&mode)){
        edit=false;body='';title='';search='';parent='';mode=null
        await open();error='Доступ или расположение страницы изменились.'
      }
    }catch(e){clear();throw e}
  }
  async function enter(){
    const value=secret;secret=''
    key=local?(await api('/auth/local','POST',{login,password:value})).session:value.trim()
    await load()
  }
  async function copyLink(){
    if(!page)return
    const label=page.title.replace(/[\\[\]!`*_<>~]/g,char=>'\\'+char).replace(/[\r\n]/g,' ')
    try{
      await navigator.clipboard.writeText('['+label+'](#/page/'+page.id+')')
      copied=true
      setTimeout(()=>copied=false,2500)
    }catch{throw Error('Браузер запретил копирование. Скопируйте адрес страницы из адресной строки.')}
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
    if(requested)sessionStorage.setItem('requested',requested)
    else sessionStorage.removeItem('requested')
    sessionStorage.setItem('proof',attempt.proof)
    location.assign(attempt.url)
  }
  async function boot(){
    const callback=location.pathname==='/callback'
    const params=new URLSearchParams(location.search)
    if(callback)history.replaceState(null,'','/')
    enabled=(await api('/healthz')).psina
    if(callback){
      requested=sessionStorage.getItem('requested')??undefined
      sessionStorage.removeItem('requested')
      const proof=sessionStorage.getItem('proof')
      sessionStorage.removeItem('proof')
      if(!proof||params.size!==3||!['code','state','iss'].every(k=>params.has(k)))throw Error('Вход через PSina отменён.')
      key=(await api('/auth/psina/finish','POST',{...Object.fromEntries(params),proof})).session
      await load()
    }
  }
  function begin(create=false,child=false){
    panel=false;mode=null;parent=child?page?.id??'':''
    editStamp=space?.stamp??''
    versions=[];historyOpen=false
    if(create)page=null
    title=page?.title??'';body=page?.body??'';preview=false;edit=true;error=''
  }
  async function save(){
    const saved=await api(page?endpoint+'/'+page.id:endpoint,page?'PUT':'POST',{
      title,body,base_revision:page?.revision??0,stamp:editStamp,
      ...(page?{}:{space_id:selected,parent_id:parent||null})})
    edit=false;search='';parent=''
    await load(saved.id)
  }
  onMount(()=>{
    void run(boot)
    const timer=setInterval(()=>{
      if(signed&&role!=='owner'&&!busy){
        busy=true
        void refresh().catch(()=>{error='Сеанс завершён. Войдите заново.'}).finally(()=>{busy=false})
      }
    },5000)
    function follow(){
      const id=location.hash.match(/^#\/page\/([\w-]+)$/)?.[1]
      if(!signed){requested=id;return}
      if(busy||edit){history.replaceState(null,'',page?'#/page/'+page.id:'/');return}
      if(id)void run(async()=>{showList(await api(endpoint));await open(id)})
    }
    window.addEventListener('hashchange',follow)
    return ()=>{clearInterval(timer);window.removeEventListener('hashchange',follow)}
  })
</script>
{#snippet brand()}
  <div class="brand"><svg aria-hidden="true" width="32" height="32" viewBox="0 0 32 32" fill="none">
    <rect width="32" height="32" rx="9" fill="#166552"/><path d="M7 9h4l5 3 5-3h4v14h-4l-5 2-5-2H7zM16 12v13" stroke="white" stroke-width="1.8" stroke-linejoin="round"/>
  </svg>SHARillA</div>
{/snippet}
{#snippet tree(key:string,depth:number)}
  {#each children.get(key)??[] as row (row.id)}
    {@const nested=children.has(row.id)}
    {@const folded=collapsed.includes(row.id)}
    <div class="tree-row" class:active={item?.id===row.id&&!panel&&!mode} style:padding-left={Math.min(depth,8)*13+'px'}>
      {#if nested}
        <button class="twist" aria-expanded={!folded} aria-label={(folded?'Развернуть ':'Свернуть ')+row.title}
          onclick={()=>collapsed=folded?collapsed.filter(id=>id!==row.id):[...collapsed,row.id]}>{folded?'▸':'▾'}</button>
      {:else}<span class="leaf" aria-hidden="true">·</span>{/if}
      <button class="node" disabled={busy||edit} onclick={()=>run(()=>open(row.id))}>{row.title}</button>
    </div>
    {#if nested&&!folded}{@render tree(row.id,depth+1)}{/if}
  {/each}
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
      <div class="spaceControls">
        {#if lib?.spaces.length}
          <label for="spaces">Пространство</label>
          <div class="spaceSelect">
            <select id="spaces" disabled={busy||edit} bind:value={()=>selected,(id)=>{void run(()=>choose(id))}}>
              {#each lib.spaces as s}
                <option value={s.id}>{s.title}</option>
              {/each}
            </select>
            {#if space?.manage}<button title="Настройки пространства" aria-label="Настройки пространства" disabled={busy||edit} onclick={()=>run(()=>settings('space'))}>⚙</button>{/if}
          </div>
        {/if}
        {#if role==='owner'}
          <button class="textAction" disabled={busy||edit} onclick={()=>run(()=>settings('create'))}>＋ Новое пространство</button>
        {/if}
      </div>
      <div class="searchBox">
        <svg aria-hidden="true" width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><circle cx="10" cy="10" r="7"/><path d="m15 15 6 6"/></svg>
        <input type="search" aria-label="Поиск по тексту и названиям" maxlength="256" placeholder="Поиск по всей базе" bind:value={search}/>
      </div>
      {#if search.trim()}
        {#key visibility}
          <Results query={search} complete={value=>search=value} {api} {visit} {lib} disabled={busy||edit}/>
        {/key}
      {:else}
        <div class="caption">Страницы · {current.length}</div>
        <nav aria-label="Дерево страниц">{@render tree('',0)}</nav>
      {/if}
      {#if space?.write}<button class="primary" disabled={busy||edit} onclick={()=>begin(true)}>＋ Новая страница</button>{/if}
      {#if lib?.archived.length}
        <button class="textAction" disabled={busy||edit} onclick={()=>run(()=>settings('archive'))}>Архив · {lib.archived.length}</button>
      {/if}
      {#if role==='owner'}
        <button class:current={panel} disabled={busy||edit} onclick={()=>run(async()=>{mode=null;panel=!panel; if(!panel)await load(page?.id);else showList(await api(endpoint))})}>Управление доступом</button>
      {/if}
    </aside>
    <main>
      <header><span>{display}</span><div class="tools"><button disabled={busy||edit} onclick={()=>run(()=>load(page?.id))}>Обновить</button>
        <button disabled={busy} onclick={()=>run(async()=>{try{await api('/auth/logout','POST')}finally{clear()}})}>Выйти</button></div>
      </header>
      <section>
        {#if error}<p role="alert">{error}</p>{/if}
        {#if role==='operator'&&diagnostics}
          <p class="diagnostics">Служба работает · SHARillA {diagnostics.version} · {diagnostics.postgres?'PostgreSQL '+diagnostics.postgres:'SQLite '+diagnostics.sqlite} · PSina {diagnostics.psina?'настроена':'отключена'}</p>
        {/if}
        {#if mode&&lib}
          {#key mode}
            <TreeSettings {mode} {lib} {space} {item} {api} done={choose} cancel={()=>run(()=>load(item?.id))}/>
          {/key}
        {:else if panel&&role==='owner'}
          <Access {pages} spaces={lib?.spaces??[]} {api} close={()=>run(async()=>{panel=false;await load(page?.id)})}/>
        {:else if edit}
          <p class="crumb">{space?.title} / {parent?index.get(parent)?.title:page?'Правка':'Новая страница'}</p>
          <div class="bar"><span>Markdown</span><button onclick={()=>preview=!preview}>{preview?'К тексту':'Предпросмотр'}</button></div>
          <input class="title" placeholder="Название страницы" aria-label="Название страницы" maxlength="180" bind:value={title}/>
          {#if preview}<article>{@html md.render(body)}</article>
          {:else}<textarea bind:value={body} placeholder="Начните писать…" aria-label="Текст страницы"></textarea>{/if}
          <div class="bar"><button disabled={busy} onclick={()=>run(async()=>{edit=false;await load(page?.id)})}>Отмена</button>
          <button class="primary" disabled={!title.trim()||busy} onclick={()=>run(save)}>Сохранить</button></div>
        {:else if page}
          <div class="crumb">
            <span>{space?.title}</span>
            {#each branch.slice(0,-1) as ancestor}
              <span>/</span><button disabled={busy} onclick={()=>run(()=>open(ancestor.id))}>{ancestor.title}</button>
            {/each}
          </div>
          <div class="bar"><span>Ревизия {page.revision}</span>
          <div class="tools">
          {#if canHistory}
            <button disabled={busy} onclick={()=>run(showHistory)}>История</button>
            {#if !historyOpen}<button disabled={busy} onclick={()=>run(exportPage)}>Скачать .md</button>{/if}
          {/if}
          {#if item?.write&&!historyOpen}<button disabled={busy} onclick={()=>begin()}>Редактировать</button>{/if}</div></div>
          {#if historyOpen}
            <div class="versions">
              <div class="bar">История страницы<button disabled={busy} onclick={()=>run(()=>open(page?.id))}>К текущей версии</button></div>
              {#each versions as v}
                <button class:current={v.revision===page.revision} disabled={busy} onclick={()=>run(async()=>{page=await api(endpoint+'/'+v.id+'/revisions/'+v.revision)})}>v{v.revision} · {v.title}</button>
              {/each}
            </div>
          {/if}
          {#if !historyOpen&&(item?.write||space?.manage)}
            <div class="page-actions">
              <button disabled={busy} onclick={()=>run(copyLink)}>{copied?'Ссылка скопирована':'Скопировать Markdown-ссылку'}</button>
              {#if item?.write}<button disabled={busy} onclick={()=>begin(true,true)}>＋ Дочерняя страница</button>{/if}
              {#if space?.manage}
                <button disabled={busy} onclick={()=>run(()=>settings('page'))}>Доступ к странице</button>
                <button disabled={busy} onclick={()=>run(()=>settings('move'))}>Переместить</button>
              {/if}
            </div>
          {/if}
          <h1>{page.title}</h1>
          <article>{@html md.render(page.body)}</article>
          {#if !historyOpen}
            {#key visibility}
              <Results target={page.id} {api} {visit} disabled={busy}/>
            {/key}
          {/if}
        {:else}
          <h1>{current.length?'Выберите страницу':full?'Здесь пока нет страниц':'Нет доступных страниц'}</h1>
          {#if !full}<p>{role==='operator'?'Владелец может выдать временный доступ к отдельной ревизии.':role==='owner'?'Создайте пространство или откройте архив.':'Владелец может предоставить доступ к пространству.'}</p>{/if}
          {#if space?.write&&!current.length}<p>Создайте первую страницу с описанием проекта или инструкцией для команды.</p>{/if}
        {/if}
      </section>
    </main>
  </div>
{/if}
