// node tools/diagrams.cjs /path/to/mako v0.8.0
const {chromium}=require('playwright')
const {dirname,join}=require('node:path')
const fs=require('node:fs')
const git=(...args)=>require('node:child_process').execFileSync('git',['-C',process.argv[2],...args],{encoding:'utf8'})
const version=process.argv[3]
const jobs={
 'context-compaction': 'flowchart TD\n A["下次请求前检查占用"] -->|"达到 80%"| B["裁剪旧的大块工具输出"]\n B --> C{"仍达到阈值？"}\n C -->|是| D["总结早期对话，保留最近的消息"]\n C -->|否| E["保留裁剪结果"]\n D --> F["归档原文，保存新会话内容"]\n E --> F',
 'interaction-redesign':'sequenceDiagram\n participant UI as 终端\n participant RT as 运行时\n participant M as 模型\n RT-->>UI: 达到轮数上限，提示暂停\n UI->>RT: 空输入按 Enter，继续原任务\n RT->>RT: 校验最后一条消息\n RT->>M: 已有对话 + 上次工具结果\n M-->>RT: 返回回答\n RT-->>UI: 显示结果',
 'real-model-smoke':'flowchart TD\n A["准备 src/config.txt"] --> B["mako run 请求修改 timeout"]\n B --> C{"完整文件与预期一致？"}\n C -->|否| D["失败，检查文件差异"]\n C -->|是| E{"用过 edit_file？"}\n E -->|否| F["警告，检查是否整体重写"]\n E -->|是| G["通过"]'
}
for(const file of git('ls-tree','-r','--name-only',version,'docs').split('\n').filter(f=>/technical-design\.md$|architecture\.md$/.test(f))){
 const slug=file.split('/')[1].replace('.md','')
 let n=0
 for(const m of git('show',version+':'+file).matchAll(/^```mermaid\s*\n([\s\S]*?)^```/gm)){
   jobs[slug+'-'+(++n)]=m[1].replace(/^flowchart LR/m,slug==='cli-distribution'?'flowchart TD':'flowchart LR')
 }
}
;(async()=>{
 const browser=await chromium.launch({channel:'chrome',args:['--disable-gpu']})
 try{
 const page=await browser.newPage({viewport:{width:2200,height:1300}})
 await page.addScriptTag({path:join(dirname(require.resolve('mermaid/package.json')),'dist/mermaid.min.js')})
 await page.evaluate(()=>mermaid.initialize({startOnLoad:false,deterministicIds:true,deterministicIDSeed:'mako',securityLevel:'strict',theme:'base',htmlLabels:false,flowchart:{htmlLabels:false,curve:'basis',padding:16},themeVariables:{fontFamily:'PingFang SC, sans-serif',primaryColor:'#e1fac0',primaryBorderColor:'#7b9d56',primaryTextColor:'#182811',lineColor:'#4c6333',edgeLabelBackground:'#fff',secondaryColor:'#eef5e8',tertiaryColor:'#f7f9f4',actorBkg:'#e1fac0',actorBorder:'#7b9d56',actorTextColor:'#182811',noteBkgColor:'#f7f9f4',noteBorderColor:'#b6c8a4'}}))
 for(let [slug,code] of Object.entries(jobs)){
   try{
     const svg=await page.evaluate(async ({code,slug})=>{
       const {svg}=await mermaid.render('diagram-'+slug,code)
       const doc=new DOMParser().parseFromString(svg,'image/svg+xml')
       if(doc.querySelector('parsererror')) throw Error(doc.querySelector('parsererror').textContent.slice(0,180))
       const s=doc.documentElement
       const [, ,w,h]=s.getAttribute('viewBox').split(/\s+/)
       s.setAttribute('width',w);s.setAttribute('height',h);s.removeAttribute('style')
       return new XMLSerializer().serializeToString(s)
     },{code,slug})
     fs.writeFileSync('blog/'+slug+'.svg',svg)
     console.log('ok',slug)
   }catch(e){console.error(slug,e.message.slice(0,300));process.exitCode=1}
 }
 }finally{await browser.close()}
})()
