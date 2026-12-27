<script lang="ts">
  import type {Api} from './editing'
  import type {Page} from './library'
  import {md} from './markdown'
  let {api,page}:{api:Api,page:Page}=$props()
  type Card={title:string,detail:string}
  const keys=$derived.by(()=>{
    const result=new Set<string>()
    for(const t of md.parse(page.body,{})){
      if(t.level!==0||t.type!=='fence')continue
      const id=t.info.trim().match(/^sharilla-ext-([\w-]{1,128})$/)?.[1]
      const obj=t.content.trim()
      if(id&&/^[\w-]{1,128}$/.test(obj))result.add(id+'/'+obj)
      if(result.size===16)break
    }
    return [...result]
  })
  let items=$state<Record<string,Card|null>>({})
  $effect(()=>{
    const refs=keys,base='/api/v1/pages/'+page.id+'/extensions/',revision=page.revision
    if(!refs.length)return
    const signal=new AbortController()
    async function refresh(){
      await Promise.all(refs.map(async key=>{
        const [name,object_id]=key.split('/')
        try{
          const card=await api(base+name,'POST',{revision,object_id},signal.signal)
          if(!signal.signal.aborted)items[key]=card
        }catch{if(!signal.signal.aborted)items[key]=null}
      }))
    }
    void refresh()
    const timer=setInterval(()=>void refresh(),5000)
    return ()=>{clearInterval(timer);signal.abort()}
  })
</script>
{#each keys as key}
  {@const item=items[key]}
  <div class="page-card external" class:missing={!item}>
    <span>{key.split('/')[0]}</span>
    {#if item}<strong>{item.title}</strong><div>{item.detail}</div>
    {:else}{item===null?'Карточка недоступна':'Загрузка…'}{/if}
  </div>
{/each}
