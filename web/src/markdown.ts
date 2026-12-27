import MarkdownIt from 'markdown-it'
import type {Entry,Section} from './library'

export const md=new MarkdownIt({html:false})
md.renderer.rules.image=(tokens,i)=>{
  const token=tokens[i],url=String(token.attrGet('src')??'')
  if(/^sharilla-file:[A-Za-z0-9_-]{43}$/.test(url))return '<span class="attachment-mark" contenteditable="false">▤ '+md.utils.escapeHtml(token.content||'Вложение')+'</span>'
  const key=url.match(/^sharilla-image:([A-Za-z0-9_-]{43})$/)?.[1]
  const alt=md.utils.escapeHtml(token.content)
  if(!key)return md.utils.escapeHtml('!['+token.content+']('+url+')')
  return '<span class="local-image" contenteditable="false"><img data-key="'+key+'" alt="'+alt+'"><span>'+alt+'</span></span>'
}
const originalFence=md.renderer.rules.fence!
type Context={headings:Map<number,string>,pages:Map<string,Entry>,cards:boolean}

md.renderer.rules.heading_open=(tokens,i,options,context,renderer)=>{
  const env=context as Context
  const token=tokens[i]
  const id=token.level===0&&token.map?env.headings.get(token.map[0]):undefined
  if(id)token.attrSet('id','section-'+id)
  return renderer.renderToken(tokens,i,options)
}

md.renderer.rules.fence=(tokens,i,options,context,renderer)=>{
  const env=context as Context
  const token=tokens[i]
  const id=token.content.trim()
  if(token.level===0&&/^sharilla-ext-[\w-]{1,128}$/.test(token.info.trim())&&/^[\w-]{1,128}$/.test(id)){
    return '<span class="attachment-mark">Карточка · '+md.utils.escapeHtml(token.info.trim().slice(13))+'</span>'
  }
  if(!env.cards||token.level!==0||token.info.trim()!=='sharilla-page'||!/^[-\w]{1,128}$/.test(id)){
    return originalFence(tokens,i,options,context,renderer)
  }
  const target=env.pages.get(id)
  if(!target)return '<div class="page-card missing">Запись недоступна</div>'
  return '<a class="page-card" href="#/page/'+id+'"><span>Страница · v'+target.revision+'</span><strong>'+
    md.utils.escapeHtml(target.title)+'</strong></a>'
}

// Use inert symbols in task lists. A document cannot trigger a write.
md.core.ruler.after('inline','tasks',state=>{
  state.tokens.forEach((t,i)=>{
    if(t.type!=='inline'||state.tokens[i-2]?.type!=='list_item_open')return
    const text=t.children?.[0]
    if(text?.type==='text')text.content=text.content.replace(/^\[([ xX])\]\s/,(_,v)=>v===' '?'☐ ':'☑ ')
  })
})

export function render(body:string,pages:Map<string,Entry>,cards:boolean,sections:Section[]=[]){
  return md.render(body,{pages,cards,headings:new Map(sections.map(s=>[s.line,s.id]))})
}

export function sectionSource(text:string,s:Section){
  return new TextDecoder('utf-8',{ignoreBOM:true}).decode(new TextEncoder().encode(text).slice(s.start,s.end))
}

export function address(id:string,revision?:number,section?:string){
  return '#/page/'+id+(revision?'/v/'+revision:'')+(section?'/section/'+section:'')
}

export function parseAddress(hash:string){
  const m=hash.match(/^#\/page\/([\w-]+)(?:\/v\/([1-9]\d*))?(?:\/section\/([\w-]+))?$/)
  if(m)return {id:m[1],revision:m[2]?Number(m[2]):undefined,section:m[3]}
}
