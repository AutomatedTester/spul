import {open,sleep} from './lib.mjs';
const [,,br,head]=process.argv; const t=await open(br,head!=='headful'); console.log('=====',t.ver);
const O='<option>Austria</option><option>Cameroon</option><option disabled>Canada Old</option><option>Canada</option><option hidden>Hid</option><optgroup label="Rest"><option>Canada East</option><option id=x>Denmark</option></optgroup><optgroup disabled label="Off"><option>No</option></optgroup><option>Zed</option>';
const T=async(n,html,f)=>{await t.load(html);try{await Promise.race([f(),sleep(6000).then(()=>{throw new Error('6 s')})]);const l=await t.log();console.log(`# ${n}\n  value: ${await t.value()}\n  ${l.join(', ').slice(0,700)}`)}catch(e){console.log(`# ${n}\n  FAILED ${e.message}`)}};
const S=a=>`<select ${a}>${O}</select>`;
const D=n=>Array(n).fill('Down');
if(br==='firefox'){
 await T('click, Alt+Up, Down x4',S(''),async()=>{await t.click('select');await sleep(200);await t.keys(['+Alt','Up','-Alt',...D(4)])});
 await T('click, Esc, Down x4',S(''),async()=>{await t.click('select');await sleep(200);await t.keys(['Esc',...D(4)])});
 await T('click, no pause, Alt+Up, Down x4',S(''),async()=>{await t.click('select');await t.keys(['+Alt','Up','-Alt',...D(4)])});
 await T('click, Alt+Up, Down x5',S(''),async()=>{await t.click('select');await t.keys(['+Alt','Up','-Alt',...D(5)])});
}else{
 await T('click, Down x4, Enter',S(''),async()=>{await t.click('select');await t.keys([...D(4),'Enter'])});
 await T('click, Down x5, Enter (past hidden and off)',S(''),async()=>{await t.click('select');await t.keys([...D(5),'Enter'])});
 await T('click, Enter on what is chosen',S(''),async()=>{await t.click('select');await t.keys(['Enter'])});
 await T('base-select: click, Down x4, Enter','<style>select,::picker(select){appearance:base-select}</style>'+S(''),async()=>{await t.click('select');await t.keys([...D(4),'Enter'])});
 await T('base-select: click, click option','<style>select,::picker(select){appearance:base-select}</style>'+S(''),async()=>{await t.click('select');await sleep(300);await t.click('#x')});
}
await T('none chosen: focus, click..',S('')+'<script>document.querySelector("select").selectedIndex=-1</script>',async()=>{await t.click('select');await t.keys(br==='firefox'?['+Alt','Up','-Alt',...D(1)]:['Down','Enter'])});
await T('multiple: click option',S('multiple size=10'),()=>t.click('#x'));
await T('multiple: click one, Ctrl+click another',S('multiple size=10'),async()=>{await t.click('#x');await t.click('option:last-child','Ctrl')});
await T('size=8 single: click option',S('size=8'),()=>t.click('#x'));
await T('click with a handler that fills the list on mousedown','<select onmousedown="if(this.length<2)for(const o of [1,2,3])this.add(new Option(\'n\'+o))"><option>Pick</option></select>',async()=>{await t.click('select');await sleep(100);await t.keys(br==='firefox'?['+Alt','Up','-Alt',...D(2)]:[...D(2),'Enter'])});
await t.close();process.exit()
