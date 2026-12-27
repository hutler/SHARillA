<script lang="ts">
  import {address} from './markdown'
  import type {Page,Section} from './library'
  let {page,historyOpen,write,busy,copy,edit}:{
    page:Page,historyOpen:boolean,write:boolean,busy:boolean,
    copy:(section:Section)=>void,edit:(section:Section)=>void
  }=$props()
</script>

{#if page.sections.length}
  <details open={page.sections.length<=5}>
    <summary>Содержание · {page.sections.length}</summary>
    {#each page.sections as s (s.id)}
      <div class="section-row">
        <a style:padding-left={12*Math.max(0,s.level-2)+'px'} href={address(page.id,historyOpen?page.revision:undefined,s.id)}
          onclick={e=>{if(e.currentTarget.hash===location.hash)document.getElementById('section-'+s.id)?.scrollIntoView()}}>{s.title||'Без названия'}</a>
        <button disabled={busy} aria-label={'Ссылка на раздел '+s.title} onclick={()=>copy(s)}>Ссылка</button>
        {#if write&&!historyOpen}
          <button disabled={busy} aria-label={'Править раздел '+s.title} onclick={()=>edit(s)}>Править</button>
        {/if}
      </div>
    {/each}
  </details>
{/if}

<style>
  details{background:#f4f8f6;border:1px solid #dce7e2;border-radius:12px;padding:12px 16px;margin:20px 0}
  summary{cursor:pointer;font-size:14px;font-weight:600;color:#42635b}
  .section-row{display:flex;align-items:center;gap:4px;padding-top:6px;flex-wrap:wrap}
  a{font-size:15px;flex:1;min-width:80px;text-decoration:none}
  a:hover{text-decoration:underline}
  button{font-size:13px;color:#245948;padding:3px 7px;background:transparent;border-color:transparent}
</style>
