// Standalone launcher copied with a verified single-file server.
import {mkdirSync} from 'node:fs';
import {fileURLToPath} from 'node:url';
import {join} from 'node:path';
import {once} from 'node:events';
import {spawn} from 'node:child_process';
import {createServer} from 'node:net';
import {setTimeout as wait} from 'node:timers/promises';
const root=fileURLToPath(new URL('.',import.meta.url));
const data=join(root,'data');
mkdirSync(data,{recursive:true});
const socket=createServer().listen(Number(process.env.PORT||0),'127.0.0.1');
await once(socket,'listening');
const port=String(socket.address().port);
await new Promise(done=>socket.close(done));
const url='http://127.0.0.1:'+port;
const child=spawn(process.execPath,['--permission','--allow-fs-read='+root,'--allow-fs-write='+data,'server.mjs'],{
  cwd:root,env:{SystemRoot:process.env.SystemRoot,PORT:port,DB_PATH:join(data,'application.sqlite')},stdio:'inherit'
});
const exited=once(child,'exit');
for(const signal of ['SIGINT','SIGTERM'])process.once(signal,()=>child.kill());
try{
  let ready=false;
  for(let i=0;i<60&&child.exitCode===null&&!child.signalCode;i++){
    await wait(100);
    try{
      const response=await fetch(url,{signal:AbortSignal.timeout(800)});
      if(response.ok&&response.headers.get('content-type')?.includes('text/html')){ready=true;break;}
    }catch{}
  }
  if(!ready)throw Error('Le serveur local ne répond pas en HTML.');
  console.log('Ouvrir '+url+' dans le navigateur. Arrêt avec Ctrl+C.');
  const [code]=await exited;
  process.exitCode=code??0;
}finally{
  if(child.exitCode===null&&!child.signalCode)child.kill();
}
