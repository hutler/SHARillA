import {md} from './markdown'
export type DraftData={
  space_id:string,parent_id:string|null,page_id:string|null,section_id:string|null,
  stamp:string,base_revision:number,title:string,body:string
}
export type Draft=DraftData & {id:string,version:number,updated:number}
export type Api=(path:string,method?:string,data?:object,signal?:AbortSignal,requestId?:string)=>Promise<any>
export type PictureSource={api:Api,path:string,revision?:number,content:string}

// Each mounted view owns its blob URLs. Remove them together with the view.
export function pictures(el:HTMLElement,source:PictureSource){
  let cancel=()=>{}
  function load(s:PictureSource){
    cancel()
    const signal=new AbortController()
    const blobs:string[]=[]
    queueMicrotask(()=>{
      if(signal.signal.aborted)return
      for(const img of el.querySelectorAll<HTMLImageElement>('img[data-key]')){
        img.removeAttribute('src')
        if(!s.path)continue
        const url=s.path+'/images/'+img.dataset.key+(s.revision?'?revision='+s.revision:'')
        s.api(url,'GET',undefined,signal.signal).then((blob:Blob)=>{
          if(signal.signal.aborted||!el.contains(img))return
          const ref=URL.createObjectURL(blob)
          blobs.push(ref)
          img.src=ref
        }).catch(()=>{if(!signal.signal.aborted)img.alt='Изображение недоступно'})
      }
    })
    cancel=()=>{signal.abort();blobs.forEach(ref=>URL.revokeObjectURL(ref))}
  }
  load(source)
  return {update:load,destroy:()=>cancel()}
}

export function eol(text:string){return text.includes('\r\n')?'\r\n':'\n'}
export function position(raw:string,normalized:number){
  if(!raw.includes('\r'))return normalized
  let i=0
  for(let n=0;n<normalized&&i<raw.length;n++,i++){
    if(raw[i]==='\r'&&raw[i+1]==='\n')i++
  }
  return i
}
export function lineParts(raw:string){
  const starts=[0]
  for(const match of raw.matchAll(/\r\n|\n|\r/g))starts.push(match.index!+match[0].length)
  return starts
}
// Preserve unchanged lines exactly, including mixed endings in fenced blocks.
export function spliceSource(old:string,value:string){
  const prev=old.replace(/\r\n?/g,'\n')
  let start=0,suffix=0
  while(start<Math.min(prev.length,value.length)&&prev[start]===value[start])start++
  while(suffix<Math.min(prev.length,value.length)-start&&prev.at(-1-suffix)===value.at(-1-suffix))suffix++
  return old.slice(0,position(old,start))+value.slice(start,value.length-suffix).replaceAll('\n',eol(old))+old.slice(position(old,prev.length-suffix))
}
export function highlight(raw:string){
  const esc=md.utils.escapeHtml
  let fence=''
  return raw.replace(/\r\n?/g,'\n').split('\n').map(line=>{
    const f=line.match(/^ {0,3}([~]{3,}|[\x60]{3,})/)
    if(fence||f){
      if(!fence)fence=f![1]
      else if(f&&f[1].startsWith(fence))fence=''
      return '<span class="syn-code">'+esc(line)+'</span>'
    }
    if(/^ {0,3}#{1,6}\s/.test(line))return '<span class="syn-heading">'+esc(line)+'</span>'
    return esc(line).replace(/(\*\*[^*]+\*\*|\x60[^\x60]+\x60|!?\[[^\]]*\]\([^)]+\)|^\s*[-+*]\s)/g,'<span class="syn-mark">$1</span>')
  }).join('\n')+'\n'
}

type Block={start:number,end:number,source:string,kind:string}
export function blocks(raw:string):Block[]{
  const starts=lineParts(raw)
  const result:Block[]=[]
  for(const token of md.parse(raw,{})){
    if(token.level!==0||!token.map||token.nesting<0||token.type==='inline')continue
    const start=starts[token.map[0]], stop=starts[token.map[1]]??raw.length
    if(start===undefined||start<(result.at(-1)?.end??0))continue
    const text=raw.slice(start,stop).replace(/[\r\n]+$/,'')
    result.push({start,end:start+text.length,source:text,kind:token.type})
  }
  return result
}

export function lineMarkdown(node:Node):string{
  if(node.nodeType===Node.TEXT_NODE)return (node.textContent??'').replaceAll('\u00a0',' ')
  if(!(node instanceof HTMLElement))return ''
  const value=Array.from(node.childNodes).map(lineMarkdown).join('')
  switch(node.tagName){
    case 'B':case 'STRONG':return '**'+value+'**'
    case 'EM':case 'I':return '*'+value+'*'
    case 'S':case 'DEL':case 'STRIKE':return '~~'+value+'~~'
    case 'CODE':return '`'+value+'`'
    case 'A':return '['+value+']('+(node.getAttribute('href')??'')+')'
    case 'BR':return '\n'
    case 'DIV':case 'P':return (node.previousSibling?'\n\n':'')+value
    case 'SPAN':{
      const img=node.querySelector('img[data-key]') as HTMLImageElement|null
      if(img)return '!['+img.alt+'](sharilla-image:'+img.dataset.key+')'
    }
  }
  return value
}
