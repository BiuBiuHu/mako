const directory = document.querySelector('#blog')
if (directory) {
  const field = directory.querySelector('input')
  const buttons = directory.querySelectorAll('[data-filter]')
  const cards = Array.from(directory.querySelectorAll('.story'))
  const groups = directory.querySelectorAll('.highlights,.directory')
  let topic = '全部'
  for (const el of directory.querySelectorAll('.find,.topics')) el.hidden = false
  function filter() {
    const terms = field.value.trim().toLowerCase().split(/\s+/)
    let count = 0
    for (const button of buttons) button.setAttribute('aria-pressed', String(button.dataset.filter === topic))
    for (const card of cards) {
      const text = (card.textContent + ' ' + card.dataset.keys).toLowerCase()
      card.hidden = (topic !== '全部' && card.dataset.topic !== topic) || !terms.every(term => text.includes(term))
      if (!card.hidden) count++
    }
    for (const group of groups) group.hidden = !group.querySelector('a:not([hidden])')
    directory.querySelector('output').textContent = count + ' 篇'
    directory.querySelector('.empty').hidden = !!count
  }
  buttons.forEach(button => button.addEventListener('click', () => {
    topic = button.dataset.filter
    filter()
  }))
  field.addEventListener('input', filter)
  directory.querySelector('.empty button').addEventListener('click', () => {
    field.value = ''
    topic = '全部'
    filter()
    field.focus()
  })
  filter()
}
const design = document.querySelector('#design')
if (design) {
  function reveal() {
    if (location.hash === '#design' || location.hash.startsWith('#part-')) {
      design.open = true
      document.getElementById(location.hash.slice(1))?.scrollIntoView()
    }
  }
  reveal()
  window.addEventListener('hashchange', reveal)
  document.querySelector('.toc a[href="#design"]').addEventListener('click', () => { design.open = true })
  const links = Array.from(document.querySelectorAll('.toc a[href^="#"]'))
  const observer = new IntersectionObserver(entries => {
    for (const e of entries) if (e.isIntersecting) {
      for (const a of links) a.classList.toggle('active', a.hash === '#' + e.target.id)
    }
  }, {rootMargin:'-100px 0px -55% 0px'})
  links.slice(1).forEach(a => observer.observe(document.getElementById(a.hash.slice(1))))
}

if (design && window.HTMLDialogElement) {
  const dialog = document.createElement('dialog')
  dialog.className = 'viewer'
  dialog.setAttribute('aria-label','查看配图')
  dialog.innerHTML = '<form method="dialog"><a target="_blank" rel="noopener">新窗口查看 ↗</a><button>关闭 ×</button></form><div tabindex="0"><img alt=""></div>'
  document.body.append(dialog)
  const panel = dialog.querySelector('div')
  const img = dialog.querySelector('img')
  img.src = document.querySelector(".post figure img").src
  for (const link of document.querySelectorAll('figure a')) {
    link.addEventListener('click', e => {
      if (e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return
      e.preventDefault()
      const original = link.closest('figure').querySelector('img')
      img.src = link.href
      img.alt = original.alt
      img.width = Math.max(original.naturalWidth, Number(original.getAttribute('width')))
      dialog.querySelector('a').href = link.href
      dialog.showModal()
      panel.scrollTo(0,0)
    })
  }
  dialog.addEventListener('click', e => { if (e.target === dialog) dialog.close() })
}

for(const box of document.querySelectorAll('.verify')){
  if (!navigator.clipboard?.writeText) continue
  const button = document.createElement('button')
  button.type = 'button'
  button.className = 'copy-test'
  button.textContent = '复制命令'
  button.setAttribute('aria-live','polite')
  button.addEventListener('click', async () => {
    try {
      await navigator.clipboard.writeText(box.querySelector('code').textContent)
      button.textContent = '已复制'
    } catch {
      button.textContent = '请选中命令手动复制'
    }
    setTimeout(() => { button.textContent = '复制命令' }, 2500)
  })
  box.append(button)
}
