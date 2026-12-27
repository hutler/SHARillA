<script lang="ts">
  import {md} from './markdown'
  import type {Api} from './editing'
  import pdfUrl from 'pdfjs-dist/build/pdf.mjs?url'
  import workerUrl from 'pdfjs-dist/build/pdf.worker.mjs?url'

  type Info={id:string,name:string,size:number,mime:string,provider:string,version:number}
  let {api,path,content,revision,replace,base=''}:{
    api:Api,path:string,content:string,revision?:number,base?:string,replace?:(key:string)=>void
  }=$props()
  function entries(text:string){
    const files=new Map<string,string>()
    if(!text.includes('sharilla-'))return files
    for(const token of md.parse(text,{}))for(const item of token.children??[]){
      if(item.type!=='image')continue
      const key=String(item.attrGet('src')).match(/^sharilla-(?:image|file):([\w-]{43})$/)?.[1]
      if(key)files.set(key,item.content||'Вложение')
    }
    return files
  }
  const items=$derived(entries(content)),original=$derived(entries(base))
  let chosen=$state(''),info=$state<Info>(),message=$state(''),busy=$state(false)
  let sheet=$state(1),total=$state(0),frame=$state<HTMLCanvasElement>(),pic=$state(''),sample=$state('')
  const url=$derived(path+'/files/'+chosen+(revision?'?revision='+revision:''))
  const details=$derived(url+(revision?'&':'?')+'info=true')
  async function download(){
    const current=url, name=info?.name
    if(!name)return
    try{
      const data:Blob=await api(current)
      if(current!==url||!info)return
      const a=document.createElement('a')
      a.href=URL.createObjectURL(data);a.download=name;a.click()
      setTimeout(()=>URL.revokeObjectURL(a.href),1000)
    }catch{if(current===url){chosen='';message='Файл недоступен.'}}
  }
  $effect(()=>{
    const key=chosen,source=url,metadata=details,page=sheet
    info=undefined;pic='';sample='';total=0;busy=false
    if(!key||!items.has(key)||!path)return
    const signal=new AbortController()
    busy=true;message=''
    let blob='',destroy=()=>{}
    const load=async()=>{
      const meta:Info=await api(metadata,'GET',undefined,signal.signal)
      if(signal.signal.aborted)return
      info=meta
      if(meta.mime==='application/zip')return
      const data:Blob=await api(source,'GET',undefined,signal.signal)
      if(signal.signal.aborted)return
      if(meta.mime.startsWith('image/')){
        blob=URL.createObjectURL(data);pic=blob
      }else if(meta.mime==='text/plain'){
        const text=await data.slice(0,16384).text()
        if(!signal.signal.aborted)sample=text+(data.size>16384?'\n…':'')
      }else if(meta.mime==='application/pdf'){
        try{
          const pdf:typeof import('pdfjs-dist')=await import(/* @vite-ignore */pdfUrl)
          pdf.GlobalWorkerOptions.workerSrc=workerUrl
          const bytes=await data.arrayBuffer()
          if(signal.signal.aborted)return
          const task=pdf.getDocument({data:bytes,useWorkerFetch:false,useWasm:false,
            maxImageSize:16000000,disableFontFace:true,isOffscreenCanvasSupported:false})
          destroy=()=>{void task.destroy().catch(()=>{})}
          const doc=await task.promise
          const view=await doc.getPage(page)
          if(signal.signal.aborted||!frame)return
          total=doc.numPages
          const size=view.getViewport({scale:1})
          const viewport=view.getViewport({scale:Math.min(1200/size.width,1600/size.height,2)})
          frame.width=viewport.width;frame.height=viewport.height
          await view.render({canvas:frame,viewport,annotationMode:pdf.AnnotationMode.DISABLE}).promise
        }catch{if(!signal.signal.aborted)message='Не удалось показать PDF. Можно скачать файл.'}
      }
    }
    const hide=()=>{
      if(signal.signal.aborted)return
      info=undefined;message='Файл недоступен.';chosen=''
    }
    void load().catch(hide).finally(()=>{if(!signal.signal.aborted)busy=false})
    const timer=setInterval(()=>{void api(metadata,'GET',undefined,signal.signal).catch(hide)},5000)
    return ()=>{signal.abort();clearInterval(timer);destroy();if(blob)URL.revokeObjectURL(blob)}
  })
</script>
{#if items.size}
  <section class="files" aria-label="Вложения">
    <div class="strip">
      <strong>Вложения · {items.size}</strong>
      {#each Array.from(items) as [key,title]}
        <button class:current={chosen===key} aria-pressed={chosen===key}
          onclick={()=>{sheet=1;message='';chosen=chosen===key?'':key}}>{title}</button>
      {/each}
    </div>
    {#if message}<p role="status">{message}</p>{/if}
    {#if chosen&&items.has(chosen)}
      {#if info}
        <div class="strip">
          <span>{info.provider==='local'?'Локальный файл':'Каталог'} · v{info.version} · {info.size.toLocaleString('ru-RU')} Б</span>
          <button onclick={download}>Скачать файл</button>
          {#if replace&&original.has(chosen)&&info.provider==='local'}
            <button onclick={()=>replace?.(chosen)}>Новая версия файла</button>
          {/if}
          <button onclick={()=>{chosen='';message=''}}>Закрыть просмотр</button>
        </div>
      {/if}
      {#if busy}<p role="status">Открываю файл…</p>{/if}
      {#if info?.mime==='application/pdf'}
        {#if total>1}
          <div class="strip">
            <button disabled={busy||sheet===1} onclick={()=>sheet--}>Назад</button>
            <span>Страница {sheet} из {total}</span>
            <button disabled={busy||sheet===total} onclick={()=>sheet++}>Дальше</button>
          </div>
        {/if}
        <canvas aria-label="Предпросмотр PDF" hidden={busy||!!message} bind:this={frame}></canvas>
      {:else if pic}<img src={pic} alt={info?.name??'Вложение'}/>
      {:else if sample}<pre>{sample}</pre>{/if}
    {/if}
  </section>
{/if}
<style>
  .files{max-width:100%;margin:16px 0;padding:12px 16px;border:1px solid #d6e5df;border-radius:12px;background:#f6faf8;font-size:14px}
  .strip{display:flex;align-items:center;gap:8px;flex-wrap:wrap}
  .strip+.strip{padding-top:10px}
  strong{font-size:13px;color:#47675e;margin-right:6px}
  button{font-size:13px;padding:5px 10px;overflow-wrap:anywhere;max-width:100%}
  button.current{background:#166552;color:white}
  canvas,img{max-width:100%;max-height:58vh;object-fit:contain;margin:14px auto 0}
  canvas:not([hidden]),img{display:block}
  pre{white-space:pre-wrap;max-height:36vh;overflow:auto;overflow-wrap:anywhere}
</style>
