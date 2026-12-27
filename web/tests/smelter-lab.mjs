// A16.4: a fresh Git repo, native Smelter job, signed-in F14 readers.
// Only test installations are used. No connection to a studio server.
import assert from 'node:assert/strict'
import {execFileSync} from 'node:child_process'
import {randomBytes,randomUUID,createHash} from 'node:crypto'
import {cpSync,readFileSync,writeFileSync} from 'node:fs'
import {request} from 'node:https'
import {resolve,join} from 'node:path'
import {pathToFileURL} from 'node:url'

const digest=data=>createHash('sha256').update(data).digest('hex')
const load=(dir,path)=>import(pathToFileURL(join(dir,path)))
const save=(dir,file,data)=>writeFileSync(join(dir,file),JSON.stringify(data),{mode:0o600})
const project='tide',installation='ci'
const channel={object_type:'channel',object_id:'qa',operation:'channel.package'}
const runs={object_type:'project',object_id:project,operation:'runs.read'}

async function assign(h,run_id,sha256){
  const token=readFileSync(join(h.serverDir,'publisher.token'),'utf8').trim()
  const ca=readFileSync(join(h.serverDir,'cert.pem'))
  const status=await new Promise((ok,fail)=>{
    const req=request(h.serverUrl+'/api/v1/channels',{method:'POST',ca,agent:false,
      headers:{authorization:'Bearer '+token,'Content-Type':'application/json'}},res=>{
      res.resume()
      res.on('end',()=>ok(res.statusCode))
    })
    req.on('error',fail).end(JSON.stringify({action:'assign',project,channel:'qa',confirm:true,
      expected_id:null,request_id:randomUUID(),run_id,sha256}))
  })
  assert.equal(status,200)
}

async function build(h,smelt,until){
  const {cli,serverDir,dir}=h
  const {cmake}=await load(smelt,'tests/fixtures/probe.mjs')
  const tool=cmake(),repo=join(dir,'client')
  cpSync(join(smelt,'examples/scene'),repo,{recursive:true})
  const git=(...args)=>execFileSync('git',['-c','user.name=Tide','-c','user.email=test@example.invalid',
    '-c','core.autocrlf=false','-c','commit.gpgsign=false',...args],{cwd:repo,windowsHide:true,encoding:'utf8'}).trim()
  git('init','-b','main')
  git('add','.')
  git('commit','-m','TIDE-1 Build for QA')
  const oid=git('rev-parse','HEAD')
  const exe=process.platform==='win32'?'scene.exe':'scene'
  save(serverDir,'projects.json',{projects:[{name:project,file:'tide.yml'}]})
  save(serverDir,'scene.json',{
    engine:'Tide 1.0',scene:'Cove',camera:'harbor',seed:42,time_ms:1000,settings:'640x360',warmup:5,
    assets:[{path:'code/tide.hlsl',sha256:digest(readFileSync(join(repo,'tide.hlsl')))}],
    toolchain_file:'out/toolchain.json',build:[[tool,'-S','code','-B','out','-DCMAKE_BUILD_TYPE=Release'],
      [tool,'--build','out','--config','Release'],[tool,'-E','tar','cf','Tide.zip','--format=zip','--',exe]],
    game:['./'+exe,'pass','cpu'],package:'Tide.zip',gpu:'software',driver:'software',timeout_secs:25
  })
  save(serverDir,'tide.yml',{version:1,sources:[{kind:'git',url:repo,branch:'main',path:'code'}],
    jobs:{game:{command:[h.bin('smelter-game'),join(serverDir,'scene.json')],
      timeout_secs:180,artifacts:['Tide.zip','game.jsonl','junit.xml','screen.png']}}})
  const server=await h.startServer()
  const worker=h.startAgent('t164')
  const {pipeline_id,runs:[{run_id}]}=cli('start',project)
  const run=await until(()=>{
    const r=cli('status',run_id)
    return ['succeeded','lost','failed'].includes(r.status)&&r
  },200000)
  assert.equal(run.status,'succeeded')
  const plan=cli('details',pipeline_id)
  assert.equal(plan.project,project)
  assert.equal(plan.plan.sources[0].revision,oid)
  const game=cli('game',run_id)
  assert.equal(game.verdict,'passed')
  const {attempt_id,build:pkg}=game
  assert.equal(plan.runs[0].attempt_id,attempt_id)
  const [artifact]=cli('artifacts',run_id).filter(a=>a.path===pkg.package)
  assert.equal(artifact.attempt_id,attempt_id)
  assert.equal(artifact.sha256,pkg.sha256)
  const image=join(dir,pkg.package)
  cli('download',run_id,pkg.package,'--out',image)
  assert.equal(digest(readFileSync(image)),pkg.sha256)
  await assign(h,run_id,pkg.sha256)
  const head=cli('channels',project).find(c=>c.active&&c.channel==='qa')
  assert.equal(head.run_id,run_id)
  await h.stop(worker)
  await h.stop(server)
  const ref={instance_id:installation,project,pipeline_id,run_id,attempt_id,path:pkg.package,sha256:pkg.sha256}
  const link={schema_version:1,installation_id:installation,project_id:project,local_project:project,
    pipeline_id,run_id,attempt_id,artifact:{path:pkg.package,size:pkg.size,sha256:pkg.sha256},
    channel:{name:'qa',assignment_id:head.id}}
  const item={id:run_id,run_id,pipeline_id,attempt_id,platform:process.platform+'-x64',sequence:1,
    lineage:'tide-main',package:{name:pkg.package,size:pkg.size,sha256:pkg.sha256,file:pkg.package},
    sources:[{kind:'git',instance:'git',repository:'client',oid}]}
  save(dir,'smelter.json',{schema_version:1,instance:installation,project,items:[item]})
  return {ref,link,item,dir}
}

export async function withBuild(work){
  const smelt=resolve(process.env.SMELTER_LAB),psina=resolve(process.env.PSINA_LAB)
  const {setup,until}=await load(smelt,'tests/harness.mjs')
  const {openSmelterHost}=await load(smelt,'scripts/psina-host.mjs')
  const {bindSmelterReader}=await load(smelt,'scripts/psina-link.mjs')
  const cwd=process.cwd()
  const h=await setup()
  try{
    const result=await build(h,smelt,until)
    process.chdir(psina)
    const {withProduct}=await load(psina,'scripts/product-lab.mjs')
    const {bridge}=await load(psina,'adapters/smelter/bridge.mjs')
    await withProduct(async({connect,artists})=>{
      const host=await openSmelterHost(h.bin('smelter'),h.serverDir)
      try{
        const codes=new Map(['maria','anna'].map(name=>[name,randomBytes(32).toString('hex')]))
        const accounts=new Map([...codes].map(([name,code])=>[name,{project,digest:digest(code),
          channels:['qa'],rights:[channel.operation,runs.operation]}]))
        const adapter=bridge({installation,call:host.call,accounts})
        const identity=local_id=>({local_id,prove:()=>adapter.identify(codes.get(local_id))})
        const site=await connect({installation,kind:'smelter',local_project:project,adapter,
          ...identity('maria'),additional:[{name:'b',...identity('anna')}],targets:[runs,channel]})
        await site.setMode('pilot')
        await site.setMode('managed')
        await site.grant()
        await site.grant([runs,channel],artists.b)
        const sessions=new Map()
        async function sign(){
          sessions.set('maria',await adapter.signIn(site,await site.login()))
          sessions.set('anna',await adapter.signIn(site,await site.login(artists.b)))
        }
        await sign()
        await work({...result,session:name=>sessions.get(name),bindSmelterReader,
          revoke:()=>site.revoke(channel),restore:async()=>{await site.grant(channel);await sign()},
          disable:()=>site.setMode('standalone')})
      }finally{await host.close()}
    })
  }finally{process.chdir(cwd);await h.cleanup()}
}
