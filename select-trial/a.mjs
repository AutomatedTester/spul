import {open,sleep} from './lib.mjs';
const [,,br,head]=process.argv; const t=await open(br,head!=='headful'); console.log(t.ver,head??'headless');
const P='<select><option>Austria</option><option>Cameroon</option><option disabled>Canada Old</option><option>Canada</option><optgroup label="Rest"><option>Canada East</option><option id=x>Denmark</option></optgroup></select>';
const T=async(n,f)=>{await t.load(P);try{await Promise.race([f(),sleep(6000).then(()=>{throw new Error('6 s')})]);const l=await t.log();console.log(`\n# ${n}\n  value: ${await t.value()}\n  ${l.join('\n  ')}`)}catch(e){console.log(`\n# ${n}\n  FAILED ${e.message}`)}};
const foc=()=>t.js('(document.querySelector("select").focus(),1)');
await T('closed: focus by script, type "den"',async()=>{await foc();await t.keys(['d','e','n'])});
await T('closed: focus, Down x3',async()=>{await foc();await t.keys(['Down','Down','Down'])});
await T('open by click, Down x3, Enter',async()=>{await t.click('select');await sleep(200);await t.keys(['Down','Down','Down']);console.log('   before Enter:',await t.value(),(await t.js('log')).filter(x=>/input|change/.test(x)));await t.keys(['Enter'])});
await T('open by click, type "den", Enter',async()=>{await t.click('select');await sleep(200);await t.keys(['d','e','n']);await t.keys(['Enter'])});
await T('open by Space, Down x2, Enter',async()=>{await foc();await t.keys(['Space']);await sleep(200);await t.keys(['Down','Down','Enter'])});
await T('classic Element Click on option',()=>t.classicClick('#x'));
await t.close();process.exit()
