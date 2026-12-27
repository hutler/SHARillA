<script lang="ts">
  import type {Library,Entry} from './library'
  type Hit=Pick<Entry,'id'|'title'|'revision'> & {snippet?:string}
  type Output={total:number,results:Hit[],suggestions:string[]}
  let {query='',target,api,visit,lib,disabled,complete}:{
    query?:string,target?:string,lib?:Library|null,disabled:boolean,
    api:(path:string,method:string,data:undefined,signal:AbortSignal)=>Promise<any>,
    visit:(id:string)=>void,complete?:(value:string)=>void
  }=$props()
  const limit=12
  let offset=$state(0),result=$state<Output|null>(null),message=$state('')
  let spaceNames=$derived(new Map(lib?.spaces.map(s=>[s.id,s.title])))
  let locations=$derived(new Map(lib?.pages.map(p=>[p.id,spaceNames.get(p.space_id)])))

  $effect(()=>{if(query)offset=0})
  $effect(()=>{
    const key=target, q=query.trim(), start=offset
    const controller=new AbortController()
    result=null
    message=''
    const timer=setTimeout(async()=>{
      const path=key?'/api/v1/pages/'+key+'/backlinks':
        '/api/v1/search?'+new URLSearchParams({q,limit:String(limit),offset:String(start)})
      try{
        const data=await api(path,'GET',undefined,controller.signal)
        if(controller.signal.aborted)return
        result=key?{total:data.length,results:data,suggestions:[]}:data
      }catch(e){
        if(!controller.signal.aborted)message=e instanceof Error?e.message:'Поиск недоступен.'
      }
    },key?0:180)
    return ()=>{clearTimeout(timer);controller.abort()}
  })
  const prefixes=$derived((query.toLowerCase().replaceAll('ё','е').match(/[\p{L}\p{N}]+/gu)??[]))
  function highlight(word:string){
    const normalized=word.toLowerCase().replaceAll('ё','е')
    return prefixes.some(prefix=>normalized.startsWith(prefix))
  }
  function suggest(word:string){
    complete?.(query.trimEnd().replace(/[\p{L}\p{N}]+[^\p{L}\p{N}]*$/u,word))
  }
</script>

{#snippet marked(text:string)}
  {#each text.split(/([\p{L}\p{N}]+)/u) as token}{#if highlight(token)}<mark>{token}</mark>{:else}{token}{/if}{/each}
{/snippet}

{#if target}
  {#if result?.total}
    <div class="references">
      <h2>Ссылаются на страницу · {result.total}</h2>
      {#each result.results as hit (hit.id)}
        <button {disabled} onclick={()=>visit(hit.id)}>{hit.title} <small>↗</small></button>
      {/each}
    </div>
  {:else if message}<p role="status">{message}</p>{/if}
{:else}
  <div class="caption" role="status">{message||(result?'Найдено · '+result.total:'Поиск…')}</div>
  <nav aria-label="Результаты поиска">
    {#if result}
      {#if result.suggestions.length}
        <div class="suggestions" role="group" aria-label="Подсказки">
          {#each result.suggestions as word}
            <button {disabled} onclick={()=>suggest(word)}>{word}</button>
          {/each}
        </div>
      {/if}
      {#each result.results as hit (hit.id)}
        <button class="hit" {disabled} onclick={()=>visit(hit.id)}>
          <small>{locations.get(hit.id)??'Страница'} · v{hit.revision}</small>
          <strong>{@render marked(hit.title)}</strong>
          <span>{@render marked(hit.snippet??'')}</span>
        </button>
      {:else}<p>Ничего не найдено</p>{/each}
      {#if result.total>limit}
        <div class="pager">
          <button disabled={disabled||offset===0} onclick={()=>offset-=limit}>Назад</button>
          <span>{offset+1}–{offset+result.results.length}</span>
          <button disabled={disabled||offset+limit>=result.total} onclick={()=>offset+=limit}>Далее</button>
        </div>
      {/if}
    {/if}
  </nav>
{/if}

<style>
  .suggestions,.pager{display:flex;flex-wrap:wrap;gap:5px;margin:6px 0 12px;align-items:center}
  .suggestions button,.pager button{width:auto;margin:0;padding:4px 9px;border-radius:20px;max-width:100%;
    background:#e2eee9;color:#175948;font-size:13px;font-weight:550}
  .hit{padding:10px 12px;line-height:1.45;background:white;border:1px solid #dfe9e5;margin:6px 0}
  .hit small,.pager span{font-size:12px;font-weight:400}
  mark{background:#ffedab;color:inherit;border-radius:3px}
  .hit strong{display:block;color:#175948;font-size:15px;margin:3px 0}
  .hit span{display:block;color:#415c56;font-weight:400;font-size:13px}
  .references{margin-top:42px;padding-top:14px;border-top:1px solid #dae7e2}
  .references h2{font-size:14px;color:#516964;font-weight:500}
  .references button{margin:0 6px 6px 0;color:#155f4c;max-width:100%;overflow-wrap:anywhere}
</style>
