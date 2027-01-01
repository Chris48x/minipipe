/* Headless check of the minipipe UI. jsdom, not a browser: this proves the reactive
   wiring and structure hold together, NOT that anything looks good.
   Run: node run.mjs   (from ~/minipipe/ui-test) */
import {JSDOM} from 'jsdom'; import {readFileSync} from 'fs';
const B=new URL('../web/',import.meta.url).pathname;
const css=readFileSync(B+'app.css','utf8'), js=readFileSync(B+'app.js','utf8'),
      alp=readFileSync(B+'alpine.min.js','utf8'), thj=readFileSync(B+'theme.js','utf8'),
      scj=readFileSync(B+'scenes.js','utf8');

// two days apart, so the day-group interleaving is genuinely exercised
const dayMs=86400*1000, now=Date.now();
const todayTs=Math.floor((now-60*60*1000)/1000);          // an hour ago
const yesterdayTs=Math.floor((now-dayMs-3*3600*1000)/1000);
const ROWS=[
 {t:todayTs,src:'mic',text:'hello from the mic',dur:3.2,url:''},
 {t:todayTs-120,src:'mic',text:'second mic entry',dur:2.1,url:''},
 {t:yesterdayTs,src:'system',text:'something playing in system',dur:12.4,url:'/audio/x.wav'},
];
const SETTINGS={mic:true,system:true,lang:'en',bg:false,bg_threads:2,beam:4,live:true,threads:0,
 music_skip:false,trail_ms:800,max_s:60,audio:false,days:1,port:8421,browser:true,autostart:false,model:''};

async function boot(page,url){
  const html=readFileSync(B+page,'utf8')
    .replace(/<script src="\/(app|alpine|scenes)\.js"><\/script>/g,'');
  const dom=new JSDOM(html,{runScripts:'outside-only',pretendToBeVisual:true,url});
  const w=dom.window;
  w.fetch=async(u)=>({ok:true,status:200,json:async()=>{
    if(u.includes('/api/log')) return ROWS;
    if(u.includes('/api/live')) return {mic:{src:'mic',text:'live words',ts:1},system:null,file:null};
    if(u.includes('/api/settings')) return SETTINGS;
    if(u.includes('/api/models')) return {langs:['en','ru','uk'],installed:[],available:[{name:'fr-de.tzf',mb:35.2,installed:false}]};
    if(u.includes('/api/status')) return {version:'3.0',uptime_s:3725,entries_today:12,speed_x:71.2,mic_state:2,sys_state:0,text_bytes:2097152,audio_bytes:0,audio_on:false,backlog_s:0};
    if(u.includes('/api/levels')) return {mic:0.2,system:0};
    return {};
  },text:async()=>u.includes('/api/logtail')?'web: listening':'',status:200});
  for(const f of [thj,scj,js,alp]) w.eval(f);
  await new Promise(r=>setTimeout(r,2400)); // live() polls on a 2s interval
  return w;
}

let fail=0;
const ok=(c,label,extra='')=>{console.log((c?'  ok  ':'  FAIL')+' '+label+(extra?'  ['+extra+']':''));if(!c)fail++;};

let w=await boot('index.html','http://127.0.0.1:8531/');
let d=w.document;
console.log('LOG PAGE');
ok(d.querySelectorAll('.card').length===4,'4 cards (3 rows + 1 live)','got '+d.querySelectorAll('.card').length);
ok(d.querySelectorAll('.daysep').length>=1,'day separators render');
/* The old markup rendered every label first, then every card — TODAY and YESTERDAY
   ended up stacked with nothing between them. Assert the interleaving instead. */
const seps=[...d.querySelectorAll('.daysep')].map(e=>e.textContent.trim());
const cards=[...d.querySelectorAll('.card')];
ok(seps.length>=2,'multiple day groups present',seps.join(' + '));
ok(seps[0]==='Today'&&/Yesterday/.test(seps[1]||''),'groups are Today then Yesterday',seps.join(' + '));
const firstCardBeforeSecondSep = cards[0].compareDocumentPosition(d.querySelectorAll('.daysep')[1]) & w.Node.DOCUMENT_POSITION_FOLLOWING;
ok(!!firstCardBeforeSecondSep,'cards sit between their own labels, not after all labels');
// no two separators adjacent with no card between them
let adjacent=true;
const kids=[...d.querySelector('.feed').children];
for(let i=1;i<kids.length;i++){
  if(kids[i].classList.contains('daysep')&&kids[i-1].classList.contains('daysep')) adjacent=false;
}
ok(adjacent,'no two day labels stacked back to back');
// live partial belongs inside a day group, not floating above them
ok(d.querySelector('.daysep')?.parentElement?.contains(d.querySelector('.card.live')) ?? true,'live card is inside the feed');
ok([...d.querySelectorAll('.chip .lbl')].map(e=>e.textContent).join(',')==='mic,system','chips from data');
ok(/3 entries/.test(d.querySelector('.stats').textContent),'stats text',d.querySelector('.stats').textContent);
ok(d.querySelectorAll('audio').length===1,'audio element for url row');
ok(d.querySelectorAll('.copybtn').length===3,'3 copy buttons');
ok(!!d.querySelector('.card.live .pulse'),'live partial has pulse');
ok(d.documentElement.dataset.theme==='tokyo','default theme is tokyo');

const themeSel=[...d.querySelectorAll('select')].find(s=>s.options.length>=8);
ok(themeSel&&themeSel.options.length===8,'theme picker lists all 8 themes',themeSel?themeSel.options.length+'':'?');
for(const t of ['tokyo','rosepine','gruvbox','ayu','light','nord','solarized','hc']){
  themeSel.value=t; themeSel.dispatchEvent(new w.Event('change',{bubbles:true}));
  await new Promise(r=>setTimeout(r,40));
  ok(d.documentElement.dataset.theme===t,'theme '+t+' applies');
}

// no layout inline styles left; utilities instead
ok(!/style="flex|style="width|style="margin-left|style="padding-top/.test(d.body.innerHTML),'no layout inline styles');
ok(d.querySelectorAll('a.plain').length>=1,'a.plain used for the settings link');
ok(/\.card\.error/.test(css),'error card is a class, not an inline border');
ok(/\.wrap\{[^}]*clamp\(/.test(css),'page width scales with the viewport, not a fixed 920px');
ok(!/max-width:920px/.test(css),'no leftover fixed 920px measure');
ok(/backdrop-filter:blur\(10px\)/.test(css),'scene panels use glass, not flat translucency');
ok(/#scene\{filter:saturate/.test(css),'canvas is dimmed behind the content');

// every palette must define system audio in a non-yellow hue
const sysColors=[...css.matchAll(/--sys:(#[0-9a-f]{6})/gi)].map(m=>m[1].toLowerCase());
ok(sysColors.length===8,'all 8 themes define --sys',sysColors.length+' found');
// "yellow/gold" = green nearly as high as red (gold #fabd2f g/r=0.76). A saturated
// orange like #ff9e6b has g/r around 0.62, which is not gold.
const yellowish=(h)=>{const r=parseInt(h.slice(1,3),16),g=parseInt(h.slice(3,5),16),b=parseInt(h.slice(5,7),16);
  return r>150&&g>120&&b<110&&(g/r)>0.70;};
const yellows=sysColors.filter(yellowish);
ok(yellows.length===0,'no gold/yellow system-audio colour left',yellows.join(','));
ok(!/--mark:#[0-9a-f]{6}/i.test(css),'--mark derived from accent, not a fixed gold');
ok(/--mark:color-mix/.test(css),'--mark uses color-mix on --acc');

// motion: cards and panels animate, and reduced-motion is respected
ok(/@keyframes card-in/.test(css),'cards have an entrance animation');
ok(/prefers-reduced-motion/.test(css),'reduced-motion honoured');
ok(/animation-delay/.test(css)&&/nth-child\(12\)/.test(css),'stagger capped at 12 cards');

const sceneSel=[...d.querySelectorAll('select')].find(s=>[...s.options].some(o=>o.value==='aurora'));
ok(sceneSel&&sceneSel.options.length===5,'scene picker has 5 options');
for(const sc of ['off','embers','matrix','sunset','aurora']){
  sceneSel.value=sc; sceneSel.dispatchEvent(new w.Event('change',{bubbles:true}));
  await new Promise(r=>setTimeout(r,40));
  ok(d.documentElement.dataset.scene===sc,'scene '+sc+' applies');
}
ok(d.querySelectorAll('.card').length===4,'cards still render with scenes on');
ok(!/MP_scenes|MP_setScene/.test(d.body.innerHTML),'no raw globals in markup');

const app=w.Alpine.$data(d.body);
app.q='mic'; app.rows=[{t:1,src:'mic',text:'a mic test',dur:1,url:''}];
await new Promise(r=>setTimeout(r,80));
ok(/<mark>mic<\/mark>/.test(d.body.innerHTML),'search highlighting via x-html');
w.close();

w=await boot('settings.html','http://127.0.0.1:8531/settings');
d=w.document;
console.log('\nSETTINGS PAGE');
ok(d.querySelectorAll('section.panel').length===5,'5 panels','got '+d.querySelectorAll('section.panel').length);
ok(d.querySelectorAll('.stat').length===9,'9 diagnostic stats');
ok([...d.querySelectorAll('.stat b')][0].textContent==='v3.0','version stat');
ok(d.querySelectorAll('[data-meter]').length===2,'2 level meters');
ok(!!d.querySelector('input[x-model="s.bg_threads"]'),'bg_threads field present');
ok(d.querySelector('select[x-model="s.lang"]').options.length===3,'lang options from API');
ok(d.querySelector('.logtail').textContent.includes('listening'),'logtail loaded');
ok([...d.querySelectorAll('select')].some(s=>s.options.length===8),'settings theme picker has 8 themes');
ok(d.querySelectorAll('input.narrow').length===d.querySelectorAll('input[type=number]').length,'every number input uses .narrow','got '+d.querySelectorAll('input.narrow').length);
ok(!/undefined/.test(d.body.innerHTML),'no undefined in settings markup');
// modelmsg and the toast are legitimately blank until an action happens; everything
// bound to server data must have rendered.
const stuck=[...d.querySelectorAll('[x-text]')].filter(e=>!e.closest('template')&&!e.textContent.trim()
  &&!e.closest('.toast')&&!/modelmsg/.test(e.getAttribute('x-text')));
ok(stuck.length===0,'no unrendered x-text bindings',stuck.map(e=>e.getAttribute('x-text')).join(','));
w.close();

console.log('\n'+(fail?fail+' FAILURE(S)':'all green'));
process.exit(fail?1:0);