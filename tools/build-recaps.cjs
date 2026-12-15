const fs=require('fs'),path=require('path').posix,cp=require('child_process')
const md=require('markdown-it')({html:false,highlight:(s,l)=>{const h=require('highlight.js');return l&&h.getLanguage(l)?h.highlight(s,{language:l}).value:''}})
const esc=md.utils.escapeHtml,[repo,ref]=process.argv.slice(2)
if(!repo||!ref)throw Error('Supply source repository and frozen commit')
const git=(...a)=>cp.execFileSync('git',['-C',repo,...a],{encoding:'utf8'})
const files=git('ls-tree','-r','--name-only',ref).trim().split('\n').filter(f=>/^docs\/articles\/0.*\.md$/.test(f)).sort()
if(files.length!==5)throw Error('Expected five retrospectives')
const ids=new Map(files.map(f=>[f,path.basename(f,'.md')+'.html']))
const base='https://github.com/BiuBiuHu/mako/blob/v0.9.0/'
md.renderer.rules.table_open=()=>'<div class="table-wrap" tabindex="0"><table>'
md.renderer.rules.table_close=()=>'</table></div>'
let cards=[]
for(const [i,f] of files.entries()){
 const raw=git('show',ref+':'+f),title=raw.split('\n')[0].replace(/^# /,''),tokens=md.parse(raw.split('\n').slice(1).join('\n'),{}),heads=[]
 let lead=raw.split('\n').find(l=>l.length>35&&!/^[#>|\x60]/.test(l))||'从问题现象、根因、方案取舍到回归验证。'
 for(let j=0;j<tokens.length;j++){
  const t=tokens[j]
  if(t.type==='heading_open'){const id='part-'+j;t.attrSet('id',id);heads.push('<a href="#'+id+'">'+esc(tokens[j+1].content)+'</a>')}
  for(const c of t.children||[]){
   if(c.type==='link_open'){const h=c.attrGet('href');if(h&&!/^(https?:|#|mailto:)/.test(h)){const target=path.normalize(path.join(path.dirname(f),h));c.attrSet('href',ids.get(target)||base+target)}}
  }
 }
 const toc=heads.join(''),body=md.renderer.render(tokens,md.options,{})
 fs.writeFileSync('blog/'+ids.get(f),`<!doctype html><html lang="zh-CN"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>${esc(title)} · Mako 技术博客</title><meta name="description" content="${esc(lead.slice(0,150))}"><link rel="canonical" href="https://biubiuhu.github.io/mako/blog/${ids.get(f)}"><link rel="icon" href="../mark.svg"><link rel="stylesheet" href="../style.css?v=0.9.0"><link rel="stylesheet" href="../blog.css?v=2"></head><body class="reader"><header class="topbar"><div class="nav wrap"><a class="brand" href="../">mako<span class="word-dot">.</span></a><a href="../#blog">技术博客</a><a href="../changelog.html">更新日志</a></div></header><main id="main" class="wrap reading"><article class="post"><div class="byline"><a href="../#blog">← 技术博客</a> / 问题复盘 / Mako v0.9.0 · 2026-12-14</div><h1>${esc(title)}</h1><nav class="compact-toc" aria-label="正文目录">${toc}</nav><div class="essay">${body}</div><div class="refs"><a href="${base+f}">对照文章源码 ↗</a></div><nav class="pager"><a href="../#blog">← 全部文章</a>${i<4?'<a href="'+ids.get(files[i+1])+'">下一篇 →</a>':''}</nav></article><aside class="toc"><b>本篇目录</b>${toc}<a href="../#blog">← 全部文章</a></aside></main></body></html>`)
 cards.push(`<a class="story" data-topic="问题复盘" data-keys="${esc(raw.replaceAll('\n',' '))}" href="blog/${ids.get(f)}"><span class="subject">问题复盘 · 0${i+1}</span><strong>${esc(title)}</strong><span class="open-arrow" aria-hidden="true">↗</span></a>`)
}
let home=fs.readFileSync('index.html','utf8')
home=home.replace(/<!-- recaps:start -->[\s\S]*?<!-- recaps:end -->/,'')
if(!home.includes('data-filter="问题复盘"'))home=home.replace('<button type="button" data-filter="核心架构"','<button type="button" data-filter="问题复盘" aria-pressed="false">问题复盘</button><button type="button" data-filter="核心架构"')
home=home.replace('<div class="highlights">','<!-- recaps:start --><div class="directory recaps">'+cards.join('\n')+'</div><!-- recaps:end --><div class="highlights">').replace('25 篇','30 篇')
fs.writeFileSync('index.html',home)
console.log('PASS five complete retrospectives and searchable homepage cards')
