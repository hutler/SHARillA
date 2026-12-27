// Independent readers, intentionally unregistered. One handle per local subject,
// assignment and target. Only trusted application code supplies the callbacks.
import {isDeepStrictEqual as same} from 'node:util'

const hidden=Object.freeze({allowed:false})
const validId=s=>typeof s==='string'&&/^[a-zA-Z0-9._-]{1,128}$/.test(s)&&s!=='.'&&s!=='..'
const positive=n=>Number.isSafeInteger(n)&&n>0
const relative=s=>typeof s==='string'&&s.length<=1024&&!/[\\?#:%\x00-\x1f\x7f]/.test(s)&&
  s.split('/').every(part=>part&&part!=='.'&&part!=='..')
const digest=s=>typeof s==='string'&&/^[a-f0-9]{64}$/.test(s)

function requireRead(ok){
  if(!ok)throw new Error('unavailable')
}

// Erase the previous result before every refresh. An older response cannot
// refill the view after a denial, logout or a change of identity.
function view(authorize,observe){
  let current=hidden,epoch=0,closed=false
  function invalidate(){epoch++;current=hidden}
  return Object.freeze({
    invalidate,
    get current(){return current},
    close(){closed=true;invalidate()},
    async refresh(){
      const generation=++epoch
      current=hidden
      try{
        requireRead(!closed&&await authorize()===true&&generation===epoch)
        const result=await observe()
        requireRead(generation===epoch&&await authorize()===true&&generation===epoch)
        current=Object.freeze({allowed:true,...result})
        return current
      }catch{return hidden}
    }
  })
}

// T249 is a linked human operation. Never forward a file prefix to an agent.
// readRevision is bound to the enrolled installation, account and PSina object.
export function pinnedRevision({pin,authorize,readRevision}){
  const {installation_id,depot,depot_id,branch,revision,path,object_id}=pin
  const expected={installation_id,depot,depot_id,branch,revision,path,object_id}
  return view(authorize,async()=>{
    requireRead(validId(installation_id)&&validId(depot)&&positive(depot_id)&&positive(revision)&&
      relative(branch)&&relative(path)&&digest(object_id))
    const row=await readRevision()
    requireRead(Object.keys(expected).every(k=>row[k]===expected[k]))
    requireRead(Number.isSafeInteger(row.size)&&row.size>=0)
    return {revision:row.revision,path:row.path,object_id:row.object_id,size:row.size}
  })
}

// The managed summary is project-wide. No issue, event or attachment can
// be inferred from it, including when a detail assignment is also present.
export function projectSummary({authorize,session}){
  return view(authorize,async()=>{
    const {items}=await session.run('summary',{})
    requireRead(Array.isArray(items)&&items.length<=4)
    const seen=new Set()
    const rows=items.map(({severity,count})=>{
      requireRead(['info','warning','error','fatal'].includes(severity)&&!seen.has(severity)&&positive(count))
      seen.add(severity)
      return Object.freeze({severity,count})
    })
    return {items:Object.freeze(rows)}
  })
}

// Standalone Shnir only. The operator binds a personal native connection,
// not a managed summary session or detail.read. Avoid the detail endpoint.
export function nativeIssue({pin,actor,authorize,get}){
  const {instance_id,project,issue_id}=pin
  const target={instance_id,project,issue_id}
  const access=async()=>{
    const a=await get('/api/v1/access')
    requireRead(a.project_id===project&&a.actor_id===actor&&Array.isArray(a.scopes)&&a.scopes.includes('read')&&
      ['reader','agent'].includes(a.role)&&!a.scopes.includes('raw.read')&&!a.scopes.includes('feedback.image'))
  }
  const card=view(authorize,async()=>{
    requireRead([instance_id,project,issue_id,actor].every(validId))
    await access()
    const seen=new Set()
    let cursor=''
    for(let page=0;page<100;page++){
      const data=await get('/api/v1/projects/'+project+'/issues'+(cursor?'?cursor='+encodeURIComponent(cursor):''))
      const rows=data.items.filter(row=>row.issue_id===issue_id)
      if(rows.length){
        const [row]=rows
        requireRead(rows.length===1&&row.project_id===project&&positive(row.count)&&
          ['New','Open','Investigating','Regressed','Resolved','Ignored','Archived'].includes(row.status))
        await access()
        return {status:row.status,count:row.count}
      }
      cursor=data.next_cursor
      requireRead(typeof cursor==='string'&&cursor.length>0&&cursor.length<=1024&&!seen.has(cursor))
      seen.add(cursor)
    }
    throw new Error('unavailable')
  })
  return {card,async shnir(input){
    if(!same(input,target)){
      card.invalidate()
      return hidden
    }
    if(!(await card.refresh()).allowed)return hidden
    return {allowed:true,...target}
  }}
}
