// Run only with explicit disposable fixture roots, never with an existing server.
import {test} from 'node:test'
import assert from 'node:assert/strict'
import {join,resolve} from 'node:path'
import {pathToFileURL} from 'node:url'
import {readFileSync,rmSync} from 'node:fs'
import {projectSummary} from '../../sdk/js/related.mjs'

const hidden={allowed:false}
const load=(root,name)=>import(pathToFileURL(join(root,name)))
const live=process.env.SHARILLA_RELATED_LIVE==='1'
const fixture={skip:!live,timeout:180000}
const exe=process.platform==='win32'?'.exe':''
const cwd=process.cwd()

async function issuer(dir,work){
  const root=resolve(dir)
  try{
    process.chdir(root)
    const {withProduct}=await load(root,'scripts/product-lab.mjs')
    await withProduct(lab=>work(root,lab))
  }finally{process.chdir(cwd)}
}

test('Shnir · real PSina subject with summary.read only, no raw or detail, revoke before sync',fixture,async()=>{
  const shnir=resolve(process.env.SHNIR_LAB)
  const binary=join(shnir,'target/debug/shnir'+exe)
  const previous=process.env.SHNIR_EXE
  process.env.SHNIR_EXE=binary
  let h
  try{
    await issuer(process.env.PSINA_LAB,async(root,{connect,artists})=>{
      const {instance,libraries}=await load(shnir,'suite/runtime.mjs')
      await libraries(root)
      const {supervise}=await load(shnir,'suite/channel.mjs')
      const {scopes}=await load(shnir,'suite/bridge.mjs')
      const installation='shnir-tide',project='tide',actor='artist'
      const [summary,operator,raw]=scopes(project)
      h=await load(shnir,'tests/live.mjs')
      h.init()
      await h.start()
      h.cli('admin','projects','create',project,'Tide')
      for(const [name,role] of [[actor,'reader'],['sender','ingest']]){
        h.cli('admin','token','issue',project,name,role,'--out',h.keyfile(name))
        h.tokens[name]=readFileSync(h.keyfile(name),'utf8').trim()
      }
      await h.api('sender',h.P+'/events','POST',{schema_version:1,event_id:'case',kind:'error',
        occurred_at:new Date().toISOString(),severity:'error',environment:'qa',exception:{type:'Private'}},202)
      await h.until(async()=>(await h.api(actor,h.P+'/issues')).items.length===1)
      await h.stop(h.srv)
      const host=supervise(binary,h.data,'127.0.0.1:0')
      try{
        const subject=artists.a.id
        const local=instance({products:{shnir:{installation_id:installation,local_project:project}}},
          {actor,subject},host.call)
        const {adapter}=local
        const site=await connect({installation,kind:'shnir',local_project:project,local_id:actor,
          adapter,prove:()=>adapter.identify(h.tokens[actor]),targets:[summary]})
        await site.setMode('pilot')
        await site.setMode('managed')
        assert.equal((await local.inventory()).mode,'managed')
        const login=await site.login()
        await assert.rejects(adapter.signIn(site,login))
        await site.grant(summary)
        for(const target of [operator,raw])assert.equal(await site.check(login.accessToken,target),false)
        await assert.rejects(adapter.signIn(site,await site.login(artists.b)))
        const session=await adapter.signIn(site,login)
        const card=projectSummary({session,authorize:()=>site.check(login.accessToken,summary)})
        const visible={allowed:true,items:[{severity:'error',count:1}]}
        assert.deepEqual(await card.refresh(),visible)
        await assert.rejects(session.run('detail',{issue:'a'.repeat(32)}))
        await assert.rejects(session.run('dump',{event:'case',file:'dump'}))
        // Hold one successful response across revocation to exercise the
        // actual issuer again before returning even a previously valid count.
        const ready=Promise.withResolvers(),release=Promise.withResolvers()
        const delayed=projectSummary({authorize:()=>site.check(login.accessToken,summary),session:{
          async run(...args){
            const result=await session.run(...args)
            ready.resolve()
            await release.promise
            return result
          }
        }})
        const pending=delayed.refresh()
        await Promise.race([ready.promise,pending.then(()=>assert.fail('Summary never reached delivery'))])
        await site.revoke(summary,{offline:true})
        release.resolve()
        assert.deepEqual(await pending,hidden)
        assert.deepEqual(delayed.current,hidden)
        await assert.rejects(session.run('summary',{}))
        assert.deepEqual(await card.refresh(),hidden)
        assert.deepEqual(card.current,hidden)
        await site.sync()
        await site.grant(summary)
        assert.deepEqual(await card.refresh(),hidden)
        const fresh=projectSummary({session:await adapter.signIn(site,await site.login()),authorize:()=>true})
        assert.deepEqual(await fresh.refresh(),visible)
        site.stopAdapter()
        assert.deepEqual(await fresh.refresh(),hidden)
        await site.startAdapter()
        assert.deepEqual(await fresh.refresh(),hidden)
      }finally{await host.close()}
    })
  }finally{
    if(previous===undefined)delete process.env.SHNIR_EXE
    else process.env.SHNIR_EXE=previous
    if(h){
      await h.stop(h.srv)
      rmSync(h.tmp,{recursive:true,force:true,maxRetries:5})
    }
  }
})
