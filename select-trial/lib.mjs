import {spawn} from 'node:child_process';
export const sleep=ms=>new Promise(r=>setTimeout(r,ms));
export async function open(browser,headless=true){
  const port=9000+Math.floor(Math.random()*900);
  const exe=browser==='chrome'?process.env.CHROMEWEBDRIVER+'/chromedriver':process.env.GECKOWEBDRIVER+'/geckodriver';
  const p=spawn(exe,browser==='chrome'?[`--port=${port}`]:['--port',String(port),'--websocket-port',String(port+1000)],{stdio:'ignore'});
  const u=`http://127.0.0.1:${port}`;
  for(let i=0;i<50;i++){try{await fetch(u+'/status');break}catch{await sleep(100)}}
  const caps=browser==='chrome'?{browserName:'chrome',webSocketUrl:true,'goog:chromeOptions':{args:['--no-sandbox',...(headless?['--headless=new']:[])]}}:{browserName:'firefox',webSocketUrl:true,'moz:firefoxOptions':{args:headless?['-headless']:[]}};
  const c=async(m,path,body)=>{const r=await fetch(u+path,{method:m,headers:{'content-type':'application/json'},body:body&&JSON.stringify(body)});const j=await r.json();if(j.value?.error)throw new Error(j.value.error+': '+j.value.message.slice(0,200));return j.value};
  const s=await c('POST','/session',{capabilities:{alwaysMatch:caps}});
  const S='/session/'+s.sessionId; const ws=new WebSocket(s.capabilities.webSocketUrl);
  await new Promise((r,x)=>{ws.onopen=r;ws.onerror=x});
  let id=0;const w=new Map();ws.onmessage=e=>{const m=JSON.parse(e.data);if(w.has(m.id)){w.get(m.id)(m);w.delete(m.id)}};
  const b=(method,params)=>new Promise((r,x)=>{const n=++id;w.set(n,m=>m.type==='error'?x(new Error(method+': '+m.error+' '+m.message)):r(m.result));ws.send(JSON.stringify({id:n,method,params}))});
  const ctx=(await b('browsingContext.getTree',{})).contexts[0].context;
  const js=async(e)=>{const r=await b('script.evaluate',{expression:`JSON.stringify(${e})`,target:{context:ctx},awaitPromise:true});if(r.type==='exception')throw new Error(r.exceptionDetails.text);return r.result.value===undefined?undefined:JSON.parse(r.result.value)};
  const K={Up:'\uE013',Down:'\uE015',Enter:'\uE007',Home:'\uE011',End:'\uE010',Esc:'\uE00C',Space:' ',Tab:'\uE004',Shift:'\uE008',Ctrl:'\uE009',Alt:'\uE00A'};
  const keys=(list)=>b('input.performActions',{context:ctx,actions:[{type:'key',id:'k',actions:list.flatMap(k=>{if(k[0]==='+')return[{type:'keyDown',value:K[k.slice(1)]}];if(k[0]==='-'&&k.length>1)return[{type:'keyUp',value:K[k.slice(1)]}];const v=K[k]??k;return[{type:'keyDown',value:v},{type:'keyUp',value:v}]})}]});
  const click=async(sel,mod)=>{const [x,y]=await js(`(()=>{const r=document.querySelector(${JSON.stringify(sel)}).getBoundingClientRect();return [Math.round(r.x+r.width/2),Math.round(r.y+r.height/2)]})()`);const a=[{type:'pointer',id:'m',parameters:{pointerType:'mouse'},actions:[{type:'pointerMove',x,y},{type:'pointerDown',button:0},{type:'pointerUp',button:0}]}];if(mod)a.unshift({type:'key',id:'k',actions:[{type:'keyDown',value:K[mod]},{type:'pause'},{type:'pause'},{type:'keyUp',value:K[mod]}]});return b('input.performActions',{context:ctx,actions:a})};
  const load=async(html)=>{await b('browsingContext.navigate',{context:ctx,wait:'complete',url:'data:text/html;charset=utf-8,'+encodeURIComponent('<!doctype html>'+html+`<script>log=[];for(const t of ['pointerdown','mousedown','mouseup','click','focusin','keydown','input','change'])document.addEventListener(t,e=>{const s=document.querySelector('select');log.push((e.isTrusted?'T':'u')+' '+t+(t==='keydown'?'('+e.key+')':'')+'@'+e.target.nodeName.toLowerCase()+((t==='input'||t==='change')?'='+[...s.selectedOptions].map(o=>o.label):''))},true);</script>`)})};
  const log=async()=>{await sleep(150);const l=await js('log');await js('(log=[],1)');return l};
  const value=()=>js(`[...document.querySelector('select').selectedOptions].map(o=>o.label).join('|')`);
  const classicClick=async(sel)=>{const e=await c('POST',S+'/element',{using:'css selector',value:sel});return c('POST',S+`/element/${Object.values(e)[0]}/click`,{})};
  const close=async()=>{try{await Promise.race([c('DELETE',S),sleep(4000)])}catch{}p.kill()};
  return {b,js,keys,click,load,log,value,classicClick,close,ctx,ver:s.capabilities.browserName+' '+s.capabilities.browserVersion};
}
