import {createServer} from 'node:net'
import {request} from 'node:https'
import {once} from 'node:events'

export async function endpoint(ip='127.0.0.2',name=ip){
  const socket=createServer().listen(0,ip)
  await once(socket,'listening')
  const {port}=socket.address()
  await new Promise(resolve=>socket.close(resolve))
  const origin='https://'+name+':'+port
  return {origin,port,args:['--listen',ip+':'+port,'--origin',origin]}
}

// A separate HTTPS client that trusts only the disposable test authority.
export function client(ca,lookup){
  return (url,{method='GET',headers={},body}={})=>new Promise((resolve,reject)=>{
    const req=request(url,{method,headers,ca,lookup,servername:lookup?new URL(url).hostname:undefined,agent:false,timeout:10000},res=>{
      const data=[]
      res.on('data',part=>data.push(part))
      res.on('error',reject)
      res.on('end',()=>resolve(new Response([204,304].includes(res.statusCode)?null:Buffer.concat(data),
        {status:res.statusCode,headers:res.headers})))
    })
    req.on('timeout',()=>req.destroy(new Error('HTTPS timeout')))
    req.on('error',reject)
    req.end(body)
  })
}
