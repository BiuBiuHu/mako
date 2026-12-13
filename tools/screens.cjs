const {chromium}=require('playwright'),fs=require('fs')
const shots={
'code-mode':['code-mode/04',17,25], 'goal-mode':['goal/04',5,25], 'agent-team':['team/04',0,6],
'context-usage':['context/03',1,19], 'collapsible-tools':['qwen-reasoning/02',13,21],
'image-input':['image-input/01',28,31], 'init-command':['init/01',9,15], 'interactive-approvals':['approval/04',1,4],
'mcp':['mcp/04',1,4],'mid-run-steering':['steering/02',11,23],'todos-plan-mode':['planning/02',11,25],
'session-persistence':['session/new',4,5],'project-customization':['workbench/05',9,25],
'credentials-model-switching':['tui/06',0,10],'grep-glob':['planning/02',11,12],
'tui-architecture':['workbench/09',20,23],'agent-loop':['folding/02',13,21]
}
;(async()=>{
const b=await chromium.launch({channel:'chrome',args:['--disable-gpu']}),p=await b.newPage({deviceScaleFactor:1})
try{for(const [slug,[path,start,end]] of Object.entries(shots)){
 const [test,num]=path.split('/'),base=process.argv[2]+'/'+test+'-acceptance/',file=fs.readdirSync(base).find(n=>n.startsWith(num)&&n.endsWith('.cells.json'))
 const cells=JSON.parse(fs.readFileSync(base+file)).slice(start,end+1)
 const lines=fs.readFileSync(base+file.replace('.cells.json','.txt'),'utf8').split('\n').slice(start,end+1).map((line,i)=>{
   const styles=cells[i].filter(c=>c.text.trim())
   let n=0
   return [...line.replace(/[ │─┐┘]+$/u,'')].flatMap(ch=>{
     if(!ch.trim())return [{text:''}]
     const c=styles[n++]
     if(!c||c.text!==ch)throw Error(slug+' row '+i+' text mismatch')
     return /[\u3000-\u9fff\uff01-\uff60]/u.test(ch)?[c,{text:''}]:[c]
   })
 })
 const raw=lines.map(l=>l.map(c=>c.text).join('').replace(/[ │─┐┘]+$/u,'')).join('\n')
 if(/Users|127\.0|\/var\/|workspace-|https?:|fixture-.*key|\.0\/source|sk-/.test(raw))throw Error(raw)
 console.log(slug,raw.length)
 const w=Math.max(54,...lines.map(l=>l.findLastIndex(c=>!['',' ','│','─','┐','┘'].includes(c.text))+4))
 await p.setViewportSize({width:w*10+48,height:lines.length*28+42})
 await p.setContent('<style>body{margin:0;background:#14191d;color:#ebefea;font:16px/28px Menlo,"PingFang SC",monospace}span{position:absolute;white-space:pre}</style>')
 await p.evaluate(({lines,w})=>{
 let color=(val,d)=>val==='default'?d:/^[\da-f]{6}$/i.test(val)?'#'+val:val
 lines.forEach((l,i)=>l.slice(0,w).forEach((c,j)=>{if(!c.text)return;let el=document.createElement('span');el.textContent=c.text;Object.assign(el.style,{top:21+i*28+'px',left:24+j*10+'px',fontWeight:c.bold?'bold':'normal',color:color(c.fg,'#ebefea'),background:color(c.bg,'transparent')});document.body.append(el)}))
 },{lines,w})
 await p.evaluate(()=>document.fonts.ready);await p.waitForTimeout(120);await p.screenshot({path:'blog/'+slug+'.png'})
}}finally{await b.close()}
})()
