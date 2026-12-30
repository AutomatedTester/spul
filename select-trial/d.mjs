import {open,sleep} from './lib.mjs';
const [,,br,head]=process.argv; const t=await open(br,head!=='headful'); console.log('=====',t.ver,head??'headless',process.platform);
const O='<option>Austria</option><option>Cameroon</option><option disabled>Canada Old</option><option>Canada</option><option>Canada</option><option hidden>Hid</option><optgroup label="Rest"><option>Canada East</option><option id=x>Denmark</option></optgroup><option>\u65e5\u672c</option><option></option>';
const T=async(n,html,f)=>{await t.load(html);try{await Promise.race([f(),sleep(8000).then(()=>{throw new Error('8 s')})]);const l=await t.log();console.log(`# ${n}\n  value: ${await t.value()} index ${await t.js('document.querySelector("select").selectedIndex')}\n  ${l.join(', ').slice(0,700)}`)}catch(e){console.log(`# ${n}\n  FAILED ${e.message}`)}};
const S=`<select>${O}</select>`;
// before: make a script move next to the target, with the list closed
const near=(i,how)=>t.js(`(()=>{const s=document.querySelector('select');s.blur();s.focus();log.push('--');s.selectedIndex=${i};return 1})()`);
for(const [i,k] of [[1,'c'],[3,'c'],[4,'c'],[6,'c'],[8,'\u65e5'],[0,'a']]) await T(`click, blur+focus, stand before ${i}, type ${k}`,S,async()=>{await t.click('select');await sleep(100);await near(i-1);await t.keys([k])});
await T(`click, blur+focus, stand before 7, Down`,S,async()=>{await t.click('select');await sleep(100);await near(6);await t.keys(['Down'])});
await T(`click, blur+focus, stand before 9 (no name), Down`,S,async()=>{await t.click('select');await sleep(100);await near(8);await t.keys(['Down'])});
await T(`mousedown default prevented, focus, stand before 7, type d`,S,async()=>{await t.js('(addEventListener("mousedown",e=>e.preventDefault(),{once:true}),1)');await t.click('select');console.log('   open:',await t.js('document.querySelector("select").matches(":open")').catch(e=>e.message));await near(6);await t.keys(['d'])});
await T(`click, Down x7, Enter`,S,async()=>{await t.click('select');await sleep(300);await t.keys(['Down','Down','Down','Down','Down','Down','Enter'])});
const big='<select>'+Array.from({length:250},(_,i)=>`<option>n${i}</option>`).join('')+'</select>';
await T('250: click, Down x249, Enter',big,async()=>{await t.click('select');const a=Date.now();await t.keys([...Array(249).fill('Down'),'Enter']);console.log('   took',Date.now()-a)});
await t.close();process.exit()
