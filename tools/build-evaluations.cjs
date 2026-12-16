const fs=require('fs'),path=require('path').posix,cp=require('child_process')
const md=require('markdown-it')({html:false,highlight:(s,l)=>{const h=require('highlight.js');return l&&h.getLanguage(l)?h.highlight(s,{language:l}).value:''}})
const esc=md.utils.escapeHtml,[repo,ref]=process.argv.slice(2)
if(!repo||!ref)throw Error('Supply source repository and frozen commit')
const git=(...a)=>cp.execFileSync('git',['-C',repo,...a],{encoding:'utf8'})
const files=git('ls-tree','-r','--name-only',ref).trim().split('\n').filter(f=>/^docs\/articles\/0[67].*\.md$/.test(f)).sort()
if(files.length!==2)throw Error('Expected two evaluation retrospectives')
const ids=new Map(files.map(f=>[f,path.basename(f,'.md')+'.html']))
const base='https://github.com/BiuBiuHu/mako/blob/v0.11.0/'
md.renderer.rules.table_open=()=>'<div class="table-wrap" tabindex="0"><table>'
md.renderer.rules.table_close=()=>'</table></div>'
let cards=[]
for(const [i,f] of files.entries()){
 const raw=git('show',ref+':'+f),title=raw.split('\n')[0].replace(/^# /,''),tokens=md.parse(raw.split('\n').slice(1).join('\n'),{}),heads=[]
 let lead=i===0?'2026-12-16 的评测复盘，记录命令上限和后台进程清理对长任务的影响，以及修复后的复跑结果。':'2026-12-16 的 Terminal-Bench 评测记录，68 道有效题通过 54 道，保留原文的模型、资源与环境归因。'
 for(let j=0;j<tokens.length;j++){
  const t=tokens[j]
  if(t.type==='heading_open'){const id='part-'+j;t.attrSet('id',id);heads.push('<a href="#'+id+'">'+esc(tokens[j+1].content)+'</a>')}
  for(const c of t.children||[]){
   if(c.type==='link_open'){const h=c.attrGet('href');if(h&&!/^(https?:|#|mailto:)/.test(h)){const target=path.normalize(path.join(path.dirname(f),h));c.attrSet('href',ids.get(target)||base+target)}}
  }
 }
 const toc=heads.join(''),body=md.renderer.render(tokens,md.options,{})
 fs.writeFileSync('blog/'+ids.get(f),`<!doctype html><html lang="zh-CN"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>${esc(title)} · Mako 技术博客</title><meta name="description" content="${esc(lead.slice(0,150))}"><link rel="canonical" href="https://biubiuhu.github.io/mako/blog/${ids.get(f)}"><link rel="icon" href="../mark.svg"><link rel="stylesheet" href="../style.css?v=0.9.0"><link rel="stylesheet" href="../blog.css?v=2"></head><body class="reader"><header class="topbar"><div class="nav wrap"><a class="brand" href="../">mako<span class="word-dot">.</span></a><a href="../#blog">技术博客</a><a href="../changelog.html">更新日志</a></div></header><main id="main" class="wrap reading"><article class="post"><div class="byline"><a href="../#blog">← 技术博客</a> / 评测记录 · 2026-12-16 / 收录于 v0.11.0</div><h1>${esc(title)}</h1><nav class="compact-toc" aria-label="正文目录">${toc}</nav><p class="archive">本文保留 2026-12-16 的评测记录、环境限制与分数口径，本次发布未重跑全量评测。</p><div class="essay">${body}</div><div class="refs"><a href="${base+f}">对照文章源码 ↗</a></div><nav class="pager"><a href="../#blog">← 全部文章</a>${i<1?'<a href="'+ids.get(files[i+1])+'">下一篇 →</a>':''}</nav></article><aside class="toc"><b>本篇目录</b>${toc}<a href="../#blog">← 全部文章</a></aside></main></body></html>`)
 cards.push(`<a class="story" data-topic="问题复盘" data-keys="${esc(raw.replaceAll('\n',' '))}" href="blog/${ids.get(f)}"><span class="subject">问题复盘 · 0${i+6}</span><strong>${esc(title)}</strong><span class="open-arrow" aria-hidden="true">↗</span></a>`)
}

let home=fs.readFileSync('index.html','utf8')
home=home.replace(/<!-- eval:start -->[\s\S]*?<!-- eval:end -->/,'')
home=home.replace('<div class="highlights">','<!-- eval:start --><div class="directory evaluation">'+cards.join('\n')+'</div><!-- eval:end --><div class="highlights">').replace('30 篇','32 篇')
fs.writeFileSync('index.html',home)
console.log('PASS two complete evaluation retrospectives with source links')
