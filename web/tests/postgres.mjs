// Isolated loopback fixture. Never consume a developer's configured DB or password.
import {execFileSync} from 'node:child_process'
import {createServer} from 'node:net'
import {randomBytes} from 'node:crypto'
import {join} from 'node:path'
import {rm,writeFile} from 'node:fs/promises'
import {once} from 'node:events'

// Windows can keep handles briefly after pg_ctl has reported shutdown.
export const removeFixture=dir=>rm(dir,{recursive:true,force:true,maxRetries:6,retryDelay:100})

export async function postgres(dir){
  const run=(cmd,...args)=>execFileSync(join(process.env.PG_BIN,cmd+(process.platform==='win32'?'.exe':'')),args,
    {stdio:'ignore',windowsHide:true,timeout:60000})
  const secret=randomBytes(24).toString('hex')
  const pw=join(dir,'pgpass')
  const data=join(dir,'data')
  await writeFile(pw,secret,{mode:0o600})
  run('initdb','-D',data,'--locale=C','--encoding=UTF8','-U','sharilla_test','--auth=scram-sha-256','--pwfile='+pw)
  const listener=createServer()
  listener.listen(0,'127.0.0.1')
  await once(listener,'listening')
  const {port}=listener.address()
  listener.close()
  await once(listener,'close')
  const options='-p '+port+' -h 127.0.0.1'+(process.platform==='win32'?'':" -k ''")
  run('pg_ctl','-D',data,'-l',join(dir,'postgres.log'),'-o',options,'-w','start')
  return {
    url:'postgresql://sharilla_test:'+secret+'@127.0.0.1:'+port+'/postgres?sslmode=disable',
    stop:()=>run('pg_ctl','-D',data,'-m','fast','-w','stop')
  }
}
