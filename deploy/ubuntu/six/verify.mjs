// Called only by verify.sh on an ephemeral GitHub-hosted runner.
import assert from 'node:assert/strict'
import {spawn,execFileSync} from 'node:child_process'
import {once} from 'node:events'
import {createHash,X509Certificate,randomBytes} from 'node:crypto'
import {readFileSync,writeFileSync} from 'node:fs'
import {join} from 'node:path'
import {createInterface} from 'node:readline'
import {pathToFileURL} from 'node:url'
import {setTimeout as delay} from 'node:timers/promises'

assert.equal(process.env.RUNNER_ENVIRONMENT,'github-hosted')
const {KB_CERT_DIR:certs,KB_PILOT:pilot}=process.env
const file=name=>join(certs,name)
const {withAccounts,totp}=await import(pathToFileURL(join(process.cwd(),'scripts/account-lab.mjs')))
const {chromium}=await import(pathToFileURL(join(process.cwd(),'node_modules/playwright-core/index.mjs')))
const sudo=(...args)=>execFileSync('sudo',['-n',...args],{stdio:['ignore','inherit','inherit']})
const probe=(mode,...args)=>['python3','-I','-B',pilot,mode,'--ip','192.168.56.10','--ca',file('ca.pem'),...args]
const origin='https://kb.studio.test:8449'
const issuer='https://psina.studio.test:8443'
const pin=name=>createHash('sha256').update(new X509Certificate(readFileSync(file(name+'.pem')))
  .publicKey.export({format:'der',type:'spki'})).digest('base64')

await withAccounts(async lab=>{
  const {db,command,service,bootstrap}=lab
  const account=lab.client()
  const ref={studio:'tide',login:'owner',token:bootstrap('tide','owner')}
  const {seed,challenge}=(await account.post('setup',ref)).body
  const password=randomBytes(32).toString('base64url')
  assert.equal((await account.post('activate',{...ref,challenge,password,code:totp(seed)})).status,200)
  const {rows:[{principal_id:reader}]}=await db.migrator.query("SELECT principal_id FROM psina.local_accounts WHERE login='owner'")
  await lab.shutdown()
  const cfg=join(db.root,'server.json')
  const settings={...JSON.parse(readFileSync(cfg)),listen:'192.168.56.10:8443',server_name:'psina.studio.test',
    ca_file:file('ca.pem'),certificate_file:file('psina.pem'),private_key_file:file('psina.key')}
  writeFileSync(cfg,JSON.stringify(settings))
  const child=spawn(service,['serve',cfg,'--supervised'],{stdio:['pipe','pipe','inherit']})
  const done=once(child,'close')
  const output=createInterface({input:child.stdout})
  let browser
  try{
    const [line]=await Promise.race([once(output,'line',{signal:AbortSignal.timeout(20000)}),done.then(()=>[])])
    assert.equal(JSON.parse(line).listening,settings.listen)
    const reg=command('oidc-client','web',origin+'/callback',origin+'/backchannel')
    const registration=join(db.root,'kb.json')
    writeFileSync(registration,JSON.stringify(reg),{mode:0o600,flag:'wx'})
    sudo('chown','root:root',registration)
    const enable=probe('enable','--registration',registration,'--reader',reader)
    sudo(...enable)
    assert.throws(()=>sudo(...enable),/Command failed/)
    sudo('ip','netns','exec','kbclient',...probe('check','--direct-ip'))
    sudo('systemctl','restart','sharilla')
    await delay(1000)
    sudo(...probe('check'))
    browser=await chromium.launch({channel:'chrome',headless:true,args:[
      '--no-proxy-server','--ignore-certificate-errors-spki-list='+['psina','kb'].map(pin).join(',')]})
    const context=await browser.newContext()
    const page=await context.newPage()
    page.setDefaultTimeout(20000)
    await page.goto(origin)
    await page.getByText('Войти через PSina',{exact:true}).click()
    await page.waitForURL(u=>u.origin===issuer)
    for(const [name,value] of Object.entries({login:ref.login,password,code:totp(seed,1)})){
      await page.locator('#access [name='+name+']').fill(value)
    }
    const finish=page.waitForResponse(r=>r.url()===origin+'/auth/psina/finish')
    await page.locator('#submit').click()
    const reply=await finish
    assert.equal(reply.status(),200)
    const {session}=await reply.json()
    const probePage=await context.newPage()
    await probePage.goto(origin)
    await probePage.bringToFront()
    const access=()=>probePage.evaluate(async key=>(await fetch('/api/v1/pages',
      {headers:{Authorization:'Bearer '+key}})).status,session)
    assert.equal(await access(),200)
    // The issuer stores its CSRF value in the original sign-in tab.
    const accountPage=page
    await accountPage.bringToFront()
    await accountPage.goto(issuer+'/account')
    accountPage.once('dialog',d=>d.accept())
    await accountPage.locator('main:not([aria-busy]) #logout-all').waitFor()
    const [logout]=await Promise.all([
      accountPage.waitForResponse(r=>r.url()===issuer+'/auth/logout-all'&&r.request().method()==='POST'),
      accountPage.locator('#logout-all').click()
    ])
    assert.equal(logout.status(),200)
    await accountPage.locator('#guest').waitFor()
    for(let i=0;;i++){
      const {rows:[row]}=await db.migrator.query(
        'SELECT count(ack_at)::int AS n FROM psina.logout_queue JOIN psina.oidc_grants USING(sid) WHERE client_id=$1',[reg.client_id])
      if(row.n===1)break
      assert(i<50,'Missing signed logout acknowledgement')
      await delay(100)
    }
    assert.equal(await access(),401)
    await browser.close()
    browser=null
    console.log('Chrome MFA, bound reader, signed logout and old session denial OK')
  }finally{
    await browser?.close()
    output.close()
    child.stdin.end()
    await done
  }
  sudo(...probe('disable'))
  sudo('ip','netns','exec','kbclient',...probe('local','--direct-ip'))
  console.log('Autonomous rollback while issuer is stopped OK')
},{oidc:true})
