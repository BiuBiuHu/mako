// Build from the same immutable tag used for all source links.
const fs=require('node:fs'), path=require('node:path').posix
const hl=require('highlight.js')
const md=require('markdown-it')({html:false,highlight:(s,lang)=>lang&&hl.getLanguage(lang)?hl.highlight(s,{language:lang,ignoreIllegals:true}).value:''})
const esc=md.utils.escapeHtml
const [repo,tag]=process.argv.slice(2)
if(!repo||!/^v\d+\.\d+\.\d+$/.test(tag))throw Error('node tools/build-blog.cjs /path/to/mako v0.8.0')
const git=(...args)=>require('node:child_process').execFileSync('git',['-C',repo,...args],{encoding:'utf8'})
const files=new Set(git('ls-tree','-r','--name-only',tag).trim().split('\n'))
const base='https://github.com/BiuBiuHu/mako/blob/'+tag+'/'
const read=f=>fs.readFileSync(f,'utf8')
const write=(f,s)=>fs.writeFileSync(f,s)
const docs=[...files].filter(f=>/^docs\/.*\/technical-design\.md$/.test(f))
docs.push('docs/architecture.md','docs/interaction-redesign/04-engineering/p0-quick-fixes.md')
const sources=new Map(docs.map(f=>[f.split('/')[1].replace('.md',''),f]))
const stories=read('tools/stories.md').trim().split(/^@ /m).slice(1).map((text,i)=>{
 const [meta,lead,h1,p1,caption,h2,p2,...other]=text.trim().split('\n')
 const [id,topic,title,src,img]=meta.split(' | ')
 const file=sources.get(id)
 if(!file||!files.has(src)||!fs.existsSync('blog/'+img)||other.length||!caption.startsWith('> ')||!p2)throw Error(meta)
 const source=git('show',tag+':'+file)
 return {id,topic,title,src,img,file,source,lead,h1:h1.slice(2),h2:h2.slice(2),p1,p2,caption:caption.slice(2),keywords:source.split('\n')[0].slice(2),num:String(i+1).padStart(2,'0')}
})
if(stories.length!==docs.length||new Set(stories.map(s=>s.id)).size!==docs.length)throw Error('Missing or duplicate stories')
const lookup=new Map(stories.map(s=>[s.file,s.id+'.html']))
const featured=['agent-team','code-mode','goal-mode']
const topics=['全部',...new Set(stories.map(s=>s.topic))]
const header=read('index.html').match(/<header[\s\S]*?<\/header>/)[0]
 .replaceAll('href="#','href="../#').replace('src="mark.svg"','src="../mark.svg"').replace('href="changelog.html"','href="../changelog.html"')
const imageTag=(img,alt,dir='',lazy=true)=>{
 const data=fs.readFileSync('blog/'+img),svg=img.endsWith('.svg')
 const [w,h]=svg?data.toString().match(/viewBox="([^"]+)"/)[1].split(/\s+/).slice(2).map(Math.round):[data.readUInt32BE(16),data.readUInt32BE(20)]
 return '<img src="'+dir+img+'" alt="'+esc(alt)+'" width="'+w+'" height="'+h+'" '+(lazy?'loading="lazy"':'')+'>'
}
function figure(img,caption,primary=false){
 const txt=caption.replaceAll('`','')
 return '<figure class="'+(img.endsWith('.svg')?'diagram':'screen')+'"><a href="'+img+'" target="_blank" rel="noopener" title="打开原图">'+imageTag(img,txt,'',!primary)+'</a><figcaption>'+md.renderInline(caption)+(img.endsWith('.png')?' <span>终端验收节选 · 本地模拟服务</span>':'')+' <a class="enlarge" href="'+img+'" target="_blank" rel="noopener">查看大图 ↗</a></figcaption></figure>'
}
md.renderer.rules.table_open=()=>'<div class="table-wrap" tabindex="0"><table>'
md.renderer.rules.table_close=()=>'</table></div>'
function renderDoc(s){
 let n=0,links=[],heading=0
 const tokens=md.parse(s.source,{})
 for(let i=0;i<tokens.length;i++){
   let t=tokens[i]
   if(t.type==='heading_open'){
     const title=tokens[i+1].content.replaceAll('`','')
     if(t.tag==='h2')links.push('<a href="#part-'+heading+'">'+esc(title)+'</a>')
     t.attrSet('id','part-'+heading++)
     t.tag=tokens[i+2].tag='h'+Math.min(6,Math.max(2,Number(t.tag.slice(1))))
   }
   if(t.type==='fence'&&t.info.trim()==='mermaid'){
     const name=s.id+'-'+(++n)+'.svg'
     t.type='html_block'
     t.content=figure(name,s.keywords.split('：')[0]+' · 图 '+n)
   }
   for(const child of t.children||[]){
     if(child.type!=='link_open')continue
     const url=child.attrGet('href')
     if(/^https?:/.test(url))continue
     const full=path.normalize(path.join(path.dirname(s.file),decodeURI(url)))
     if(!files.has(full))throw Error('Broken link '+full+' from '+s.id)
     child.attrSet('href',lookup.get(full)||(full==='docs/README.md'?'../#blog':base+full))
   }
 }
 return {body:md.renderer.render(tokens,md.options,{}).replace(/[ \t]+$/gm,''),links:links.join('\n')}
}
const pagelink=(s,name)=>s?'<a href="'+s.id+'.html"><small>'+name+'</small>'+esc(s.title)+'</a>':'<a href="../#blog"><small>技术博客</small>查看全部文章</a>'
stories.forEach((s,i)=>{
 const {body,links}=renderDoc(s)
 const lead=s.lead.replaceAll('`','')
 write('blog/'+s.id+'.html',`<!doctype html>
<html lang="zh-CN"><head>
<meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>${esc(s.title)} · Mako 技术博客</title>
<meta name="description" content="${esc(lead)}">
<link rel="canonical" href="https://biubiuhu.github.io/mako/blog/${s.id}.html">
<link rel="icon" href="../mark.svg"><link rel="stylesheet" href="../style.css?v=0.8.0"><link rel="stylesheet" href="../blog.css">
<script defer src="../blog.js"></script></head>
<body class="reader"><a class="skip" href="#main">跳到正文</a>
${header}
<main id="main" class="wrap reading">
<article class="post">
<div class="byline"><a href="../#blog">← 技术博客</a> / ${s.topic} / Mako ${tag}</div>
<h1>${esc(s.title)}</h1>
<p class="lead">${md.renderInline(s.lead)}</p>
<h2 id="how">${esc(s.h1)}</h2>
<p>${md.renderInline(s.p1)}</p>
${figure(s.img,s.caption,true)}
<h2 id="check">${esc(s.h2)}</h2>
<p>${md.renderInline(s.p2)}</p>
<div class="refs">对照源码<a href="${base+s.src}">${s.src} ↗</a></div>
<details id="design"><summary>阅读完整技术方案</summary>
<div class="original">
<p class="archive">以下保留 ${tag} 仓库中的方案原文。文内版本记录、限制和后续计划以撰写时为准。 <a href="${base+s.file}">在 GitHub 阅读 ↗</a></p>
<nav aria-label="方案目录" class="inside">${links}</nav>
${body}</div></details>
<nav class="pager" aria-label="继续阅读">${pagelink(stories[i-1],'← 上一篇')}${pagelink(stories[i+1],'下一篇 →')}</nav>
</article>
<aside class="toc"><b>本篇目录</b>
<a href="#main">开篇</a><a href="#how">${esc(s.h1)}</a><a href="#check">${esc(s.h2)}</a><a href="#design">完整技术方案</a>
<nav aria-label="技术方案章节">${links}</nav>
<a href="../#blog">← 全部文章</a></aside>
</main>
<footer class="wrap footer"><a class="brand" href="../">mako<span class="word-dot">.</span></a><a href="../#blog">技术博客</a><a href="../changelog.html">更新日志</a></footer>
</body></html>
`)
})
const entries=[...featured.map(id=>stories.find(s=>s.id===id)),...stories.filter(s=>!featured.includes(s.id))]
const card=s=>`<a class="story" data-topic="${s.topic}" data-keys="${esc(s.id+' '+s.keywords+' '+s.lead+' '+s.p1+' '+s.p2)}" href="blog/${s.id}.html">
${featured.includes(s.id)?'<div class="preview">'+imageTag(s.img,'','blog/')+'</div>':''}
<span class="subject">${s.topic}</span><strong>${esc(s.title)}</strong><span class="open-arrow" aria-hidden="true">↗</span></a>`
const section=`<!-- BLOG -->
<section id="blog" class="section wrap" aria-labelledby="blog-title">
<div class="blog-head"><div><p class="overline">MAKO ENGINEERING</p><h2 id="blog-title">技术博客<span>.</span></h2></div>
<label class="find" hidden><span aria-hidden="true"></span><input type="search" aria-label="搜索技术博客" placeholder="搜文章、工具或命令"></label></div>
<div class="topics" hidden role="group" aria-label="筛选主题">${topics.map((t,i)=>`<button type="button" data-filter="${t}" aria-pressed="${!i}">${t}</button>`).join('')}<output aria-live="polite">${entries.length} 篇</output></div>
<div class="highlights">${entries.slice(0,3).map(card).join('\n')}</div>
<div class="directory">${entries.slice(3).map(card).join('\n')}</div>
<p class="empty" hidden>没有找到相关文章。<button type="button">查看全部文章</button></p>
</section>
<!-- /BLOG -->`
const home=read('index.html')
write('index.html',home.includes('<!-- BLOG -->')?home.replace(/<!-- BLOG -->[\s\S]*?<!-- \/BLOG -->/,()=>section):home.replace('<section class="faq-section',()=>section+'\n<section class="faq-section'))
console.log(stories.length+' articles from '+tag)
