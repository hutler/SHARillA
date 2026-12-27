<script lang="ts">
  import {tick,untrack,onDestroy} from 'svelte'
  import type {Entry,Page} from './library'
  import type {Api,DraftData,Draft} from './editing'
  import {blocks,highlight,spliceSource,position,eol,pictures} from './editing'
  import {render,sectionSource} from './markdown'
  import {VisualEditor} from './visual'
  import Attachments from './Attachments.svelte'
  import Difference from './Difference.svelte'
  import './editor.css'

  let {initial,page,index,api,cards,close,spaceTitle}:{
    initial:DraftData&Partial<Draft>,page:Page|null,index:Map<string,Entry>,api:Api,cards:boolean,
    close:(id?:string,section?:string)=>Promise<void>,spaceTitle:string
  }=$props()
  const original=untrack(()=>initial)
  const part=original.section_id
  function fragment(p:Page|null){
    if(!p)return ''
    if(!part)return p.body
    const section=p.sections.find(s=>s.id===part)
    if(!section)throw Error('Раздел удалён. Сохраните свой текст отдельно.')
    return sectionSource(p.body,section)
  }
  let base=$state(untrack(()=>page)),baseRev=$state(original.base_revision),stamp=$state(original.stamp)
  let title=$state(original.title),body=$state(original.body)
  let id=$state(original.id??''),version=$state(original.version??0)
  let saving=$state(false),locked=$state(false),uploading=$state(false)
  let problem=$state(''),review=$state(false),preview=$state(false),wide=$state(false)
  let outline=$state(false)
  const headings=$derived(outline?blocks(body).filter(s=>s.kind==='heading_open'):[])
  let menu=$state(false),picker=$state(false),link=$state(false),url=$state('https://')
  let mode=$state<'Markdown'|'Визуальный'|'Рядом'>('Markdown')
  const modes=['Визуальный','Markdown','Рядом'] as const
  let source=$state<HTMLTextAreaElement>(),overlay=$state<HTMLPreElement>(),viewer=$state<HTMLElement>(),files:HTMLInputElement
  let replacing='',catalog=$state(false),object=$state('')
  let visual:VisualEditor|undefined
  let target=$state('')
  const endpoint='/api/v1/drafts'
  let latestStamp=$state(original.stamp)
  const payload=$derived<DraftData>({page_id:original.page_id,parent_id:original.parent_id,
    section_id:part,space_id:original.space_id,base_revision:baseRev,stamp,title,body})
  let last=$state(untrack(()=>JSON.stringify(payload)))
  const dirty=$derived(last!==JSON.stringify(payload))
  const stale=$derived(baseRev!==(base?.revision??0)||latestStamp!==stamp)
  const path=$derived(id?endpoint+'/'+id:original.page_id?'/api/v1/pages/'+original.page_id:'')
  const imageSource=$derived({api,path,content:body,revision:!id&&base?base.revision:undefined})
  const originalText=$derived(fragment(base))
  const before=$derived((part?'':(base?.title??'')+'\n\n')+originalText)
  const after=$derived((part?'':title+'\n\n')+body)
  let pending:Promise<void>|undefined
  let timer:ReturnType<typeof setTimeout>
  let active=true
  let lastType=0
  type Snapshot={title:string,body:string}
  let past=$state<Snapshot[]>([]),future=$state<Snapshot[]>([])
  function remember(group=false){
    if(!group||Date.now()-lastType>600||!past.length){
      past.push({title,body})
      if(past.length>60)past.shift()
    }
    lastType=group?Date.now():0
    future=[]
  }
  function change(text:string,group=false){
    if(text===body||locked)return
    remember(group);body=text
  }
  function undo(redo=false){
    const from=redo?future:past,to=redo?past:future
    const next=from.pop()
    if(!next)return
    to.push({title,body});title=next.title;body=next.body;lastType=0
  }
  function err(e:unknown){return e instanceof Error?e.message:'Сбой соединения'}
  async function flush(force=false){
    clearTimeout(timer)
    while(pending)await pending
    if(!active||(!dirty&&(!force||id)))return
    const value={...payload},serialized=JSON.stringify(value)
    saving=true
    const job=async()=>{
      try{
        const saved=await api(id?endpoint+'/'+id+'?version='+version:endpoint,id?'PUT':'POST',value)
        id=saved.id;version=saved.version;last=serialized;problem=''
      }catch(e){problem=err(e);throw e}
      finally{saving=false;pending=undefined}
    }
    pending=job()
    await pending
  }
  $effect(()=>{
    const snapshot=JSON.stringify(payload)
    clearTimeout(timer)
    if(snapshot!==last&&!locked)timer=setTimeout(()=>void flush().catch(()=>{}),750)
    return ()=>clearTimeout(timer)
  })
  onDestroy(()=>{active=false;clearTimeout(timer)})
  let container:HTMLDivElement
  export async function beforeLeave(){
    if(uploading||locked)throw Error('Дождитесь окончания операции.')
    await flush()
  }
  function guard(e:BeforeUnloadEvent){
    if(dirty||saving||uploading){e.preventDefault();e.returnValue=true}
  }
  async function finish(publish:boolean){
    if(locked||uploading)return
    locked=true;problem=''
    try{
      await flush(publish)
      if(!publish){await close();return}
      const saved=await api(endpoint+'/'+id+'/publish','POST',{version})
      await close(saved.id,part??undefined)
    }catch(e){
      problem=err(e)
      if((e as {status?:number}).status===409&&publish&&id){
        try{
          const data=await api('/api/v1/pages')
          const space=data.spaces.find((s:{id:string})=>s.id===original.space_id)
          if(space){
            if(original.page_id){
              const latest:Page=await api('/api/v1/pages/'+original.page_id)
              fragment(latest)
              base=latest
            }
            latestStamp=space.stamp;review=true;preview=false
          }
        }catch(failure){problem=err(failure)}
      }
    }finally{locked=false}
  }
  function acceptBase(){
    baseRev=base?.revision??0;stamp=latestStamp;review=false;problem=''
  }
  function sync(){
    if(!source)return
    if(overlay){overlay.scrollTop=source.scrollTop;overlay.scrollLeft=source.scrollLeft}
    if(viewer){
      const size=source.scrollHeight-source.clientHeight
      viewer.scrollTop=size>0?source.scrollTop/size*(viewer.scrollHeight-viewer.clientHeight):0
    }
  }
  function mount(node:HTMLElement,opts:Parameters<VisualEditor['update']>[0]){
    const panel=new VisualEditor(node);visual=panel;panel.update(opts)
    return {update:(next:typeof opts)=>panel.update(next),destroy:()=>{panel.destroy();visual=undefined}}
  }
  function jump(start:number){
    outline=false
    if(visual){visual.jump(start);return}
    if(!source)return
    const offset=body.slice(0,start).replace(/\r\n?/g,'\n').length
    source.focus()
    source.setSelectionRange(offset,offset)
    const probe=overlay?.cloneNode(false) as HTMLPreElement|undefined
    if(probe){
      probe.textContent=source.value.slice(0,offset)+'|'
      probe.style.height='1px'
      probe.style.visibility='hidden'
      source.parentNode?.appendChild(probe)
      source.scrollTop=probe.scrollHeight-source.clientHeight/2
      probe.remove()
      sync()
    }
  }
  async function toSource(start:number,end:number){
    mode='Markdown';review=false;preview=false
    await tick()
    const offset=(v:number)=>body.slice(0,v).replace(/\r\n?/g,'\n').length
    source?.focus();source?.setSelectionRange(offset(start),offset(end))
  }
  async function insert(value:string,wrap?:[string,string]){
    menu=picker=link=false
    if(visual){visual.insert(wrap?wrap[0]+value+wrap[1]:value);return}
    const start=source?.selectionStart??body.length,end=source?.selectionEnd??start
    const a=position(body,start),b=position(body,end)
    const selection=body.slice(a,b)
    const content=wrap?wrap[0]+(selection||value)+wrap[1]:value.replaceAll('\n',eol(body))
    change(body.slice(0,a)+content+body.slice(b))
    await tick()
    source?.focus()
    const next=start+content.replace(/\r\n?/g,'\n').length
    source?.setSelectionRange(wrap?start+wrap[0].length:next,wrap?next-wrap[1].length:next)
  }
  const commands=[
    ['bold','Жирный','B'],['italic','Курсив','I'],['strikeThrough','Зачёркнутый','S'],
    ['heading','Заголовок','H₂'],['list','Список','☷'],['task','Задача','☑'],
    ['code','Код','<>'],['link','Ссылка','↗'],['table','Таблица','▦'],['image','Изображение','▧'],['file','Прикрепить файл','⊕']
  ]
  function command(cmd:string){
    menu=false
    if(cmd==='link'){link=!link;picker=false;return}
    if(cmd==='image'||cmd==='file'){selectFile('',cmd==='image');return}
    if(cmd==='card'){picker=true;link=false;return}
    if(visual?.format(cmd))return
    const wraps:Record<string,[string,string]>={bold:['**','**'],italic:['*','*'],strikeThrough:['~~','~~'],code:['`','`'],heading:['## ',''],list:['- ',''],task:['- [ ] ','']}
    if(cmd==='table'){void insert('\n\n| Название | Значение |\n| --- | --- |\n| Строка | Данные |\n\n');return}
    if(wraps[cmd])void insert(cmd==='heading'?'Заголовок':'Текст',wraps[cmd])
  }
  function makeLink(){
    if(!/^(https?:\/\/|#\/page\/)[^\s<>]+$/i.test(url)){problem='Укажите HTTP(S) или внутреннюю ссылку.';return}
    const value=url.replaceAll(')','%29')
    if(!visual?.format('link',value))void insert('Ссылка',['[',']('+value+')'])
    link=false;problem=''
  }
  function selectFile(previous='',images=false){
    replacing=previous
    files.accept=images?'image/png,image/jpeg,image/webp':'.pdf,.zip,.txt,.md,.csv,.json,.png,.jpg,.jpeg,.webp'
    files.click()
  }
  async function upload(file?:File,previous='',reference=''){
    if((!file&&!reference)||locked||uploading)return
    uploading=true;problem=''
    try{
      await flush(true)
      const path=endpoint+'/'+id
      const query=new URLSearchParams({name:file?.name||'attachment'})
      if(previous)query.set('previous',previous)
      const value=reference?await api(path+'/references','POST',{object:reference}):await api(path+'/files?'+query,'POST',file)
      const image=!reference&&value.mime.startsWith('image/')
      const label=(reference?'Вложение':value.name).replace(/[\[\]\\\r\n]/g,' ')
      const mark='!['+label+'](sharilla-'+(image?'image':'file')+':'+value.id+')'
      if(active){
        if(previous){
          const pattern=new RegExp('!\\[[^\\]\\n]*\\]\\(sharilla-(?:image|file):'+previous+'\\)','g')
          let updated=body
          for(const span of blocks(body).reverse()){
            if(span.kind==='fence'||span.kind==='code_block')continue
            const text=span.source.replaceAll(pattern,()=>mark)
            if(text!==span.source)updated=updated.slice(0,span.start)+text+updated.slice(span.end)
          }
          if(updated===body)throw Error('Исходная ссылка изменилась. Проверьте Markdown.')
          change(updated)
        }else await insert('\n\n'+mark+'\n\n')
        catalog=false;object=''
        await flush()
      }
    }catch(e){problem=reference?'Источник отключён или файл недоступен.':err(e)}finally{uploading=false}
  }
  function paste(e:ClipboardEvent){
    const file=e.clipboardData?.files[0]
    if(file){e.preventDefault();void upload(file)}
  }
  function hotkey(e:KeyboardEvent){
    if(e.isComposing||!container?.contains(e.target as Node))return
    if(e.key==='Escape'){if(menu||picker||link||outline||catalog)menu=picker=link=outline=catalog=false;else wide=false;return}
    if(locked)return
    const el=e.target as HTMLElement
    if(e.key==='/'&&!e.ctrlKey&&!e.metaKey&&(
      (source&&el===source&&/(^|\n)$/.test(source.value.slice(0,source.selectionStart)))||
      (el.isContentEditable&&!el.innerText.trim()))){
      e.preventDefault();menu=true;return
    }
    if(!e.ctrlKey&&!e.metaKey)return
    if(e.code==='KeyS'){e.preventDefault();void flush(true).catch(()=>{});return}
    if(el.tagName==='INPUT'&&el.getAttribute('aria-label')!=='Название страницы')return
    if(e.code==='KeyZ'||e.code==='KeyY'){e.preventDefault();undo(e.shiftKey||e.code==='KeyY')}
    if(preview||review)return
    if(e.code==='KeyB'||e.code==='KeyI'){e.preventDefault();command(e.code==='KeyB'?'bold':'italic')}
  }
</script>
<svelte:window onbeforeunload={guard} onkeydown={hotkey}/>
<div class="composer" class:wide role="group" aria-label="Редактор страницы"
  bind:this={container} onpaste={paste} ondragover={e=>e.preventDefault()} ondrop={e=>{e.preventDefault();void upload(e.dataTransfer?.files[0])}}>
  <div class="bar editor-head">
    <span>{spaceTitle} / {part?'Правка раздела':base?'Правка · v'+baseRev:original.parent_id?'Дочерняя страница':'Новая страница'}</span>
    <div class="tools">
      <span class="save-state" role="status">{uploading?'Загрузка файла…':saving?'Сохранение…':dirty?'Ожидает записи':id?'✓ Черновик сохранён':'Личный черновик'}</span>
      {#if !review&&!preview&&!part}<button class="contents" aria-expanded={outline} onclick={()=>outline=!outline}>Оглавление</button>{/if}
      <button onclick={()=>wide=!wide} aria-label={wide?'Свернуть редактор':'На весь экран'} title={wide?'Свернуть':'На весь экран'}>{wide?'↙':'⛶'}</button>
    </div>
  </div>
  {#if outline&&!review&&!preview}
    <nav class="headings" aria-label="Оглавление черновика">
      {#each headings as h}
        <button onclick={()=>jump(h.start)}>{h.source.split(/\r?\n/)[0]}</button>
      {:else}
        <span>Добавьте заголовок, чтобы перейти к нему из оглавления.</span>
      {/each}
    </nav>
  {/if}
  {#if part}
    <h2>{title}</h2><p class="caption">Редактируется один раздел до следующего заголовка.</p>
  {:else}
    <input class="title" placeholder="Название страницы" aria-label="Название страницы" maxlength="180" value={title}
      disabled={locked||review} oninput={e=>{remember(true);title=e.currentTarget.value}}/>
  {/if}
  <div class="bar editor-tabs">
    <div class="mode-switch">
      {#each modes as tab}
        <button class:chosen={!preview&&!review&&mode===tab} title={tab==='Рядом'?'Разделённый просмотр':tab} aria-pressed={!preview&&!review&&mode===tab}
          onclick={()=>{mode=tab;preview=review=menu=picker=link=false}}>{tab}</button>
      {/each}
    </div>
    <div class="tools">
      {#if base}<button class:current={review} onclick={()=>{review=!review;preview=false}}>Изменения</button>{/if}
      <button class:current={preview} onclick={()=>{preview=!preview;review=false}}>{preview?'К тексту':'Предпросмотр'}</button>
    </div>
  </div>
  {#if stale}
    <div class="conflict">
      Публикация или права изменились. Сравните черновик с текущей версией{base?' v'+base.revision:''}. Объедините правки вручную. При публикации текст черновика заменит текущий текст.
      {#if review}<button onclick={acceptBase}>Принять текущую версию за основу</button>
      {:else}<button onclick={()=>{preview=false;review=true}}>Сравнить</button>{/if}
    </div>
  {/if}
  {#if problem}
    <p role="alert">{problem}</p>
    {#if dirty&&!locked&&!saving&&!uploading}
      <button onclick={()=>{if(confirm('Закрыть без записи последних правок? Сохранённая копия останется на сервере.'))void close()}}>Закрыть без записи</button>
    {/if}
  {/if}
  <div class="editor-frame" inert={locked}>
    <input type="file" accept="image/png,image/jpeg,image/webp" hidden bind:this={files}
      onchange={e=>{void upload(e.currentTarget.files?.[0],replacing);e.currentTarget.value=''}}/>
    {#if review}
      <Difference {before} {after}/>
    {:else if preview}
      <article class="editor-pane" use:pictures={imageSource}>{@html render(body,index,cards)}</article>
    {:else}
      <div class="format-tools" role="toolbar" aria-label="Форматирование">
        <button title="Отменить (Ctrl+Z)" aria-label="Отменить правку" disabled={!past.length} onmousedown={e=>e.preventDefault()} onclick={()=>undo()}>↶</button>
        <button title="Повторить (Ctrl+Y)" aria-label="Повторить правку" disabled={!future.length} onmousedown={e=>e.preventDefault()} onclick={()=>undo(true)}>↷</button>
        {#each commands as cmd,i}
          {#if [0,3,7].includes(i)}<span class="divider"></span>{/if}
          <button title={cmd[1]} aria-label={cmd[1]} class={cmd[0]} onmousedown={e=>e.preventDefault()} onclick={()=>command(cmd[0])}>{cmd[2]}</button>
        {/each}
        <button class="slash" aria-label="Команды" title="Команды (/)" onmousedown={e=>e.preventDefault()} onclick={()=>menu=!menu}>/</button>
      </div>
      {#if menu}
        <div class="cmd-menu">
          {#each commands.slice(3) as cmd}
            <button onmousedown={e=>e.preventDefault()} onclick={()=>command(cmd[0])}>{cmd[1]}</button>
          {/each}
          {#if cards}<button onclick={()=>command('card')}>Карточка страницы</button>{/if}
          <button onclick={()=>{menu=false;catalog=!catalog}}>Из каталога</button>
          <button onclick={()=>insert('/')}>Вставить /</button>
        </div>
      {/if}
      {#if catalog}
        <form class="inline-tools" onsubmit={e=>{e.preventDefault();void upload(undefined,'',object.trim())}}>
          <input aria-label="ID объекта каталога" placeholder="ID объекта подключённого каталога" bind:value={object}/>
          <button disabled={!object.trim()||uploading}>Прикрепить ссылку</button>
          <button type="button" onclick={()=>catalog=false}>Закрыть</button>
        </form>
      {/if}
      {#if picker}
        <div class="inline-tools">
          <select bind:value={target} aria-label="Связанная страница">
            <option value="">Выберите страницу</option>
            {#each Array.from(index.values()) as entry}<option value={entry.id}>{entry.title} · v{entry.revision}</option>{/each}
          </select>
          <button disabled={!index.has(target)} onclick={()=>insert('\n\n~~~sharilla-page\n'+target+'\n~~~\n\n')}>Вставить карточку</button>
          <button onclick={()=>picker=false}>Закрыть</button>
        </div>
      {:else if link}
        <form class="inline-tools" onsubmit={e=>{e.preventDefault();makeLink()}}>
          <input aria-label="Адрес ссылки" bind:value={url}/>
          <button>Вставить ссылку</button><button type="button" onclick={()=>link=false}>Закрыть</button>
        </form>
      {/if}
      {#if mode==='Визуальный'}
        <article class="editor-pane rich" aria-label="Визуальное редактирование"
          use:mount={{source:body,index,cards,pics:imageSource,change:v=>change(v,true),toSource}}></article>
      {:else}
        <div class="work-area" class:split={mode==='Рядом'}>
          <div class="source-pane">
            <pre aria-hidden="true" bind:this={overlay}>{@html highlight(body)}</pre>
            <textarea bind:this={source} value={body.replace(/\r\n?/g,'\n')} aria-label="Текст страницы" spellcheck="false"
              placeholder="Начните писать или нажмите /" oninput={e=>{change(spliceSource(body,e.currentTarget.value),true);void tick().then(sync)}} onscroll={sync}></textarea>
          </div>
          {#if mode==='Рядом'}
            <article class="editor-pane" bind:this={viewer} use:pictures={imageSource}>{@html render(body,index,cards)}</article>
          {/if}
        </div>
      {/if}
    {/if}
  </div>
  <Attachments {api} {path} content={body} revision={imageSource.revision} base={originalText}
    replace={locked||uploading||review||preview?undefined:(key)=>selectFile(key)}/>
  <div class="bar editor-footer">
    <span>Ctrl+S · в черновик</span>
    <div class="tools">
      <button disabled={locked||uploading} onclick={()=>finish(false)}>В черновики</button>
      <button class="primary" title="Опубликовать ревизию" disabled={!title.trim()||locked||uploading||stale}
        onclick={()=>finish(true)}>Сохранить</button>
    </div>
  </div>
  <p class="publish-note">Кнопка справа публикует {base?'новую ревизию':'страницу'}. Черновик виден только вам.</p>
</div>
