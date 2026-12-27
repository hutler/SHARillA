<script lang="ts">
  import {diffLines} from 'diff'
  let {before,after}:{before:string,after:string}=$props()
  let changes=$derived(diffLines(before,after,{maxEditLength:1000,timeout:250}))
</script>

<div class="comparison">
  {#if before===after}
    <p>Различий нет</p>
  {:else if changes}
    <div class="legend"><span>− Удалено</span><span>+ Добавлено</span></div>
    <pre>{#each changes as part}<span class:added={part.added} class:removed={part.removed}>{part.value}</span>{/each}</pre>
  {:else}
    <p>Большой объём изменений. Обе версии показаны целиком.</p>
    <h3>Было</h3><pre>{before}</pre>
    <h3>Станет</h3><pre>{after}</pre>
  {/if}
</div>

<style>
  .comparison{margin:16px 0;border-radius:10px;background:#fff;border:1px solid #d5dfdd;overflow:hidden}
  .legend{display:flex;gap:12px;padding:12px;font-size:13px;font-weight:600}
  pre{margin:0;white-space:pre-wrap;overflow-wrap:anywhere;line-height:1.55;background:#fafcfb;
    max-height:50vh;overflow:auto;font-size:14px}
  pre span{display:block}
  .added,.legend span:last-child{background:#d8f6e5;color:#165e44}
  .removed,.legend span:first-child{background:#ffe5df;color:#8e3527}
  p,h3{padding:0 12px}
</style>
