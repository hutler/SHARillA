export type Rule = {groups:string[] | null, psina:boolean}
export type Entry = {
  id:string
  space_id:string
  parent_id?:string|null
  title:string
  revision:number
  write:boolean
  policy?:Rule|null
  effective?:Rule
}
export type Section = {id:string,title:string,line:number,level:number,start:number,end:number}
export type Page = Pick<Entry,'id'|'title'|'revision'> & {body:string,sections:Section[]}
export type Space = {
  id:string
  title:string
  stamp:string
  write:boolean
  manage:boolean
  policy?:Rule
  manager?:string|null
}
export type Archived = {space_id:string,stamp:string,id?:string,title:string}
export type Library = {
  pages:Entry[], spaces:Space[], archived:Archived[], teams?:Record<string,string>, members?:string[],
  login:string, role:string, full:boolean, write:boolean, history:boolean
}
export type Mode='create'|'space'|'page'|'move'|'archive'

export function trail(index:Map<string,Entry>,id?:string|null){
  const chain:Entry[]=[]
  let e=id?index.get(id):undefined
  while(e && chain.length<64){
    chain.unshift(e)
    e=e.parent_id?index.get(e.parent_id):undefined
  }
  return chain
}

export function audience(rule?:Rule|null){
  if(!rule)return 'Наследование'
  const groups=rule.groups===null?'все группы':rule.groups.join(', ')
  return [groups,rule.psina?'читатель PSina':''].filter(Boolean).join(' · ')||'только владельцы'
}
