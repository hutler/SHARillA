import {spawn} from 'node:child_process'
import {once} from 'node:events'
import {randomBytes} from 'node:crypto'
import {join} from 'node:path'
import {fileURLToPath} from 'node:url'
import {createInterface} from 'node:readline'

const repo=fileURLToPath(new URL('../../',import.meta.url))
export const owner=randomBytes(32).toString('base64url')
export const keyHeaders=(key=owner)=>({Authorization:'Bearer '+key})
export const binary=process.env.SHARILLA_TEST_BINARY||join(repo,'target','debug',process.platform==='win32'?'sharilla.exe':'sharilla')
export async function launch(db,...args){
  const pg=typeof db==='object'
  const flags=pg?['--postgres']:['--db',db]
  const child=spawn(binary,[...flags,...args],{windowsHide:true,env:{...process.env,SHARILLA_OWNER_KEY:owner,
    SHARILLA_POSTGRES_URL:pg?db.url:''},stdio:['ignore','pipe','inherit']})
  const lines=createInterface({input:child.stdout})
  const done=once(child,'exit')
  const url=await Promise.race([once(lines,'line').then(([line])=>line),done.then(()=>{throw Error('Service exited')})])
  return {url,async stop(){child.kill();await done}}
}
