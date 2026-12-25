const body = document.body
const drawers = ['queue', 'library']
let toastTimer

function closeDrawers() {
  drawers.forEach((name) => { document.querySelector(`[data-drawer="${name}"]`).hidden = true })
  document.querySelector('.drawer-scrim').hidden = true
}

function openDrawer(name) {
  closeModals()
  document.querySelector(`[data-drawer="${name}"]`).hidden = false
  document.querySelector('.drawer-scrim').hidden = false
  document.querySelectorAll('.drawer-tabs [data-open]').forEach((button) => {
    button.classList.toggle('active', button.dataset.open === name)
  })
  document.querySelectorAll('[data-screen-nav]').forEach((button) => button.classList.remove('active'))
}

function closeModals() {
  document.querySelectorAll('.track-popover,.confirm-backdrop,.lyric-popover,.advanced-popover').forEach((el) => { el.hidden = true })
  document.querySelector('[data-open="advanced-menu"]')?.setAttribute('aria-expanded', 'false')
}

function showMain() {
  closeDrawers()
  closeModals()
  body.dataset.screen = 'main'
  document.querySelector('.lyric-lines').hidden = false
  document.querySelector('.no-lyrics')?.remove()
  document.querySelector('.disc').classList.remove('fallback-disc')
  const center = document.querySelector('.disc-center')
  center.innerHTML = '<img src="assets/rain-cover.png" alt="歌曲封面"/>'
  document.querySelector('.song-meta h2').textContent = '雨停在你的名字里'
  document.querySelectorAll('[data-screen-nav]').forEach((button) => {
    button.classList.toggle('active', button.dataset.open === 'main')
  })
}

function showFallback() {
  closeDrawers()
  closeModals()
  const disc = document.querySelector('.disc')
  disc.classList.add('fallback-disc')
  document.querySelector('.disc-center').innerHTML = '<b>雨</b><small>VOXUNE COVER</small>'
  document.querySelector('.song-meta h2').textContent = '雨停在你的名字里'
  const lines = document.querySelector('.lyric-lines')
  lines.hidden = true
  if (!document.querySelector('.no-lyrics')) {
    const empty = document.createElement('div')
    empty.className = 'no-lyrics'
    empty.innerHTML = '<span><svg><use href="#mic"/></svg></span><h3>还没有匹配的歌词</h3><p>可在线搜索，或导入与歌曲匹配的 LRC。<br/>纯音乐也可以继续播放，不影响歌曲管理。</p><div><button class="ghost">搜索歌词</button><button class="ghost">导入 LRC</button></div>'
    lines.after(empty)
  }
}

function toast(message) {
  const el = document.getElementById('toast')
  el.textContent = message
  el.hidden = false
  clearTimeout(toastTimer)
  toastTimer = setTimeout(() => { el.hidden = true }, 1700)
}

document.addEventListener('click', (event) => {
  const open = event.target.closest('[data-open]')
  const close = event.target.closest('[data-close]')
  const play = event.target.closest('[data-play]')
  const feedback = event.target.closest('[data-toast]')

  if (open) {
    const name = open.dataset.open
    if (name === 'queue' || name === 'library') openDrawer(name)
    if (name === 'main') showMain()
    if (name === 'fallback') showFallback()
    if (name === 'track-menu' || name === 'lyric-settings' || name === 'advanced-menu') {
      const selector = `[data-panel="${name}"]`
      const popover = document.querySelector(selector)
      const willOpen = popover.hidden
      closeModals()
      popover.hidden = !willOpen
      if (name === 'advanced-menu') open.setAttribute('aria-expanded', String(willOpen))
    }
    if (name === 'delete-confirm') {
      closeDrawers()
      document.querySelector('[data-panel="delete-confirm"]').hidden = false
    }
    return
  }
  if (close) {
    const name = close.dataset.close
    if (name === 'delete-confirm' || name === 'lyric-settings') document.querySelector(`[data-panel="${name}"]`).hidden = true
    else closeDrawers()
    return
  }
  if (play) {
    const playing = body.classList.toggle('is-playing')
    play.querySelector('use').setAttribute('href', playing ? '#pause' : '#play')
    return
  }
  if (feedback) toast(feedback.dataset.toast)
})

document.addEventListener('keydown', (event) => {
  if (event.key === 'Escape') { closeDrawers(); closeModals() }
})

document.querySelectorAll('.screen-nav button').forEach((button) => {
  button.dataset.screenNav = ''
})
if (new URLSearchParams(location.search).get('bare') === '1') body.classList.add('bare')
const initial = new URLSearchParams(location.search).get('drawer')
if (initial) openDrawer(initial)
if (new URLSearchParams(location.search).get('state') === 'fallback') showFallback()
if (new URLSearchParams(location.search).get('dialog') === 'delete') document.querySelector('[data-panel="delete-confirm"]').hidden = false
