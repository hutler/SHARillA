<script lang="ts">
  import {onMount} from 'svelte'
  import MarkdownIt from 'markdown-it'
  const md = new MarkdownIt({html:false}).disable('image')
  type Entry={id:string,title:string,revision:number}
  type Page=Entry & {body:string}
  let pages=$state<Entry[]>([]), page=$state<Page|null>(null)
  let key=$state(''), secret=$state(''), error=$state(''), search=$state('')
  let write=$state(false), enabled=$state(false), signed=$state(false), busy=$state(false)
  let edit=$state(false), preview=$state(false), title=$state(''), body=$state('')
  let visible=$derived(pages.filter(p=>p.title.toLowerCase().includes(search.toLowerCase())))
  const endpoint='/api/v1/pages'

  function clear(){
    signed=false; key=''; secret=''; pages=[]; page=null; edit=false; body=''; title=''; search=''; write=false
    sessionStorage.removeItem('proof')
  }
  async function api(path:string,method='GET',data?:object){
    const res=await fetch(path,{method,headers:{
      ...(key?{Authorization:'Bearer '+key}:{}),
      ...(data?{'Content-Type':'application/json'}:{})},body:data?JSON.stringify(data):undefined})
    if(res.status===401){clear();throw Error('Доступ закрыт. Проверьте ключ или войдите заново.')}
    if(res.status===409)throw Error('Страница уже изменилась. Скопируйте свой текст и откройте последнюю версию.')
    if(!res.ok)throw Error(res.status===413?'Текст слишком большой. Ограничение запроса — 1 МБ.':'Запрос отклонён. Проверьте настройки и доступность службы.')
    return res.status===204?null:res.json()
  }
  async function run(fn:()=>Promise<void>){
    if(busy)return
    error='';busy=true
    try{await fn()}catch(e){error=e instanceof Error?e.message:'Ошибка соединения'}finally{busy=false}
  }
  async function load(id?:string){
    const data=await api(endpoint)
    pages=data.pages; write=data.write; signed=true
    const target=id||pages[0]?.id
    page=target?await api(endpoint+'/'+target):null
  }
  async function enter(){
    key=secret.trim();secret=''
    await load()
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
    if(create)page=null
    title=page?.title??'';body=page?.body??'';preview=false;edit=true;error=''
  }
  async function save(){
    const saved=await api(page?endpoint+'/'+page.id:endpoint,page?'PUT':'POST',{title,body,base_revision:page?.revision??0})
    edit=false;search='';page=saved
    pages=[saved,...pages.filter(p=>p.id!==saved.id)]
  }
  onMount(()=>{
    void run(boot)
    const timer=setInterval(()=>{
      if(signed&&!write&&!busy)void run(async()=>{try{await api(endpoint)}catch(e){clear();throw e}})
    },15000)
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
      <form onsubmit={e=>{e.preventDefault();void run(enter)}}>
        <label for="key">Ключ локального владельца</label>
        <input id="key" type="password" bind:value={secret} autocomplete="off" required placeholder="Введите ключ" />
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
      <input type="search" aria-label="Поиск по названию" placeholder="Найти по названию" bind:value={search}/>
      <div class="caption">Страницы · {visible.length}</div>
      <nav>
        {#each visible as item (item.id)}
          <button class:current={page?.id===item.id} disabled={busy||edit} onclick={()=>run(async()=>{page=await api(endpoint+'/'+item.id)})}>{item.title}</button>
        {/each}
        {#if search&&!visible.length}<p>Ничего не найдено</p>{/if}
      </nav>
      {#if write}<button class="primary" disabled={busy||edit} onclick={()=>begin(true)}>＋ Новая страница</button>{/if}
    </aside>
    <main>
      <header><span>{write?'Локальный владелец':'PSina · Чтение'}</span>
        <button disabled={busy} onclick={()=>run(async()=>{try{await api('/auth/logout','POST')}finally{clear()}})}>Выйти</button>
      </header>
      <section>
        {#if error}<p role="alert">{error}</p>{/if}
        {#if edit}
          <div class="bar"><span>Markdown</span><button onclick={()=>preview=!preview}>{preview?'К тексту':'Предпросмотр'}</button></div>
          <input class="title" placeholder="Название страницы" aria-label="Название страницы" maxlength="180" bind:value={title}/>
          {#if preview}<article>{@html md.render(body)}</article>
          {:else}<textarea bind:value={body} placeholder="Начните писать…" aria-label="Текст страницы"></textarea>{/if}
          <div class="bar"><button disabled={busy} onclick={()=>run(async()=>{edit=false;await load(page?.id)})}>Отмена</button>
          <button class="primary" disabled={!title.trim()||busy} onclick={()=>run(save)}>Сохранить</button></div>
        {:else if page}
          <div class="bar"><span>Ревизия {page.revision}</span>
          {#if write}<button disabled={busy} onclick={()=>begin()}>Редактировать</button>{/if}</div>
          <h1>{page.title}</h1>
          <article>{@html md.render(page.body)}</article>
        {:else}
          <h1>Здесь пока нет страниц</h1>
          {#if write}<p>Создайте первую страницу с описанием проекта или инструкцией для команды.</p>{/if}
        {/if}
      </section>
    </main>
  </div>
{/if}
