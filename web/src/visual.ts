import {blocks,eol,lineMarkdown,pictures,type PictureSource} from './editing'
import {render} from './markdown'
import type {Entry} from './library'
type Settings={
  source:string,index:Map<string,Entry>,cards:boolean,pics:PictureSource,
  change:(s:string)=>void,toSource:(start:number,end:number)=>void
}
type Span={start:number,end:number,source:string,kind:string}

function button(label:string,action:()=>void){
  const btn=document.createElement('button')
  btn.type='button';btn.textContent=label;btn.onclick=action
  return btn
}

function cellText(node:HTMLElement){
  return Array.from(node.childNodes).map(lineMarkdown).join('').replace(/\n+/g,' ').replaceAll('|','\\|')
}

// Each top-level block owns a slice of the original source. Editing a block
// replaces that slice only. Opaque blocks never pass through an HTML serializer.
export class VisualEditor{
  private spans:Span[]=[]
  private text=''
  private active=-1
  private images?:ReturnType<typeof pictures>
  private current?:HTMLElement
  private signature=''
  private opts!:Settings
  constructor(private root:HTMLElement){}
  destroy(){this.images?.destroy()}
  update(options:Settings){
    this.opts=options
    const signature=JSON.stringify(Array.from(options.index.values(),e=>[e.id,e.title,e.revision]))
    if(this.text!==options.source||!this.root.childElementCount){
      this.text=options.source;this.draw()
    }else if(signature!==this.signature){
      for(const row of this.root.querySelectorAll<HTMLElement>('[data-card]')){
        row.innerHTML=render(this.spans[Number(row.dataset.card)].source,options.index,options.cards)
      }
    }
    this.signature=signature
  }
  private replace(i:number,value:string){
    const span=this.spans[i]
    if(value===span.source)return
    const delta=value.length-span.source.length
    this.text=this.text.slice(0,span.start)+value+this.text.slice(span.end)
    span.source=value;span.end+=delta
    for(const next of this.spans.slice(i+1)){next.start+=delta;next.end+=delta}
    this.opts.change(this.text)
  }
  private draw(){
    this.root.replaceChildren()
    this.current=undefined
    this.active=-1
    this.spans=blocks(this.text)
    if(!this.spans.length||this.spans.at(-1)?.kind!=='paragraph_open'){
      this.spans.push({start:this.text.length,end:this.text.length,source:'',kind:'paragraph_open'})
    }
    this.spans.forEach((s,i)=>{
      const row=document.createElement('div')
      row.className='visual-block'
      row.innerHTML=render(s.source,this.opts.index,this.opts.cards)
      row.addEventListener('click',e=>{
        this.active=i
        if((e.target as HTMLElement).closest('a'))e.preventDefault()
      })
      const nl=eol(this.text)
      const editable=(el:HTMLElement,label:string,serialize:()=>string)=>{
        el.contentEditable='true'
        el.setAttribute('role','textbox')
        el.setAttribute('aria-label',label)
        el.onfocus=()=>{this.current=el;this.active=i}
        el.oninput=()=>this.replace(i,serialize())
        el.onpaste=e=>{
          if(e.clipboardData?.files.length)return
          e.preventDefault()
          document.execCommand('insertText',false,e.clipboardData?.getData('text/plain')??'')
        }
        el.ondrop=e=>e.preventDefault()
      }
      const pic=row.querySelector<HTMLImageElement>('img[data-key]')
      if(row.querySelector('.attachment-mark')){
        row.append(button('Изменить Markdown',()=>this.opts.toSource(s.start,s.end)))
      }else if(pic&&/^!\[[^\]]*\]\(sharilla-image:[\w-]+\)$/.test(s.source)){
        const caption=document.createElement('input')
        caption.setAttribute('aria-label','Описание изображения')
        caption.value=pic.alt
        caption.oninput=()=>{
          pic.alt=caption.value.replace(/[\[\]\r\n]/g,' ')
          this.replace(i,'!['+pic.alt+'](sharilla-image:'+pic.dataset.key+')')
        }
        row.querySelector('.local-image span')?.remove()
        row.append(caption,button('Убрать изображение',()=>{this.replace(i,'');this.draw()}))
      }else if(s.kind==='paragraph_open'||s.kind==='heading_open'){
        const el=row.firstElementChild as HTMLElement??document.createElement('p')
        if(!row.firstElementChild)row.append(el)
        const prefix=s.kind==='heading_open'?'#'.repeat(Number(el.tagName[1]))+' ':
          (!s.source&&s.start>0&&!this.text.endsWith(nl+nl)?nl+nl:'')
        if(s.kind==='heading_open'){
          row.dataset.level=String(el.tagName[1])
          const toggle=button('▾',()=>{
            const folded=row.classList.toggle('folded')
            toggle.textContent=folded?'▸':'▾'
            toggle.setAttribute('aria-expanded',String(!folded))
            const stack:number[]=[]
            for(const block of this.root.querySelectorAll<HTMLElement>('.visual-block')){
              const level=Number(block.dataset.level)
              while(stack.length&&stack[stack.length-1]>=level)stack.pop()
              block.hidden=stack.length>0
              if(block.classList.contains('folded'))stack.push(level)
            }
          })
          toggle.className='fold'
          toggle.setAttribute('aria-label','Свернуть или раскрыть раздел '+el.innerText)
          toggle.setAttribute('aria-expanded','true')
          row.prepend(toggle)
        }
        el.dataset.hint='Введите текст или / для команд'
        editable(el,s.kind==='heading_open'?'Заголовок раздела':'Абзац',()=>{
          const value=Array.from(el.childNodes).map(lineMarkdown).join('').replaceAll('\n',nl)
          return prefix+value
        })
      }else if(s.kind==='table_open'){
        const table=row.querySelector('table')!
        const serialize=()=>{
          const rows=Array.from(table.rows,r=>'| '+Array.from(r.cells,cellText).join(' | ')+' |')
          rows.splice(1,0,s.source.split(/\r?\n/)[1])
          return rows.join(nl)
        }
        const enable=(r:HTMLTableRowElement)=>Array.from(r.cells).forEach((cell,j)=>{
          editable(cell,'Ячейка '+(r.rowIndex+1)+', '+(j+1),serialize)
          cell.onkeydown=e=>{if(e.key==='Enter'){e.preventDefault();cell.blur()}}
        })
        Array.from(table.rows).forEach(enable)
        row.append(button('＋ Строка',()=>{
          const r=(table.tBodies[0]??table.createTBody()).insertRow()
          for(let j=0;j<table.rows[0].cells.length;j++)r.insertCell()
          enable(r);this.replace(i,serialize());r.cells[0].focus()
        }),button('＋ Столбец',()=>{
          for(const r of table.rows)r.append(document.createElement(r.rowIndex?'td':'th'))
          const rows=serialize().split(nl)
          rows[1]=rows[1].trimEnd().replace(/\|?$/,'| --- |')
          this.replace(i,rows.join(nl));this.draw()
        }))
      }else if(/^(bullet|ordered)_list_open$/.test(s.kind)&&!row.querySelector('li li,li p,pre')){
        const list=Array.from(row.querySelectorAll('li'))
        const lines=s.source.split(/\r?\n/)
        if(lines.length===list.length){
          list.forEach((item,n)=>{
            const prefix=lines[n].match(/^\s*(?:[-*+]|\d+[.)])\s+/)?.[0]??'- '
            editable(item,'Пункт '+(n+1),()=>{
              lines[n]=prefix+Array.from(item.childNodes).map(lineMarkdown).join('').replace(/^☑ /,'[x] ').replace(/^☐ /,'[ ] ')
              return lines.join(nl)
            })
          })
        }else row.append(button('Изменить Markdown',()=>this.opts.toSource(s.start,s.end)))
      }else{
        if(row.querySelector('.page-card'))row.dataset.card=String(i)
        else row.append(button('Изменить Markdown',()=>this.opts.toSource(s.start,s.end)))
      }
      this.root.append(row)
    })
    this.images?.destroy()
    this.images=pictures(this.root,this.opts.pics)
  }
  jump(start:number){
    const row=this.root.children[this.spans.findIndex(s=>s.start===start)] as HTMLElement|undefined
    if(!row)return
    for(const fold of this.root.querySelectorAll<HTMLButtonElement>('.folded .fold')){
      if(!row.hidden)break
      if(fold.compareDocumentPosition(row)&Node.DOCUMENT_POSITION_FOLLOWING)fold.click()
    }
    row.querySelector<HTMLElement>('[contenteditable=true]')?.focus()
    row.scrollIntoView({block:'center'})
  }
  format(cmd:string,arg?:string){
    const el=this.current
    if(!el||!el.isConnected||!el.contains(window.getSelection()?.anchorNode??null))return false
    if(cmd==='link'&&!arg)return false
    if(cmd==='heading'&&el.parentElement?.classList.contains('visual-block')){
      this.replace(this.active,'## '+Array.from(el.childNodes).map(lineMarkdown).join(''))
      this.draw();return true
    }
    if(['bold','italic','strikeThrough','link'].includes(cmd)){
      document.execCommand(cmd==='link'?'createLink':cmd,false,arg)
      return true
    }
    return false
  }
  insert(text:string){
    const nl=eol(this.text)
    const at=this.spans[this.active]?.end??this.text.length
    const prev=this.text.slice(0,at),next=this.text.slice(at)
    const value=prev+(prev&&!prev.endsWith(nl+nl)?nl+nl:'')+text.replaceAll('\n',nl)+(next?nl+nl:'')+next
    this.text=value;this.opts.change(value);this.draw()
  }
}
