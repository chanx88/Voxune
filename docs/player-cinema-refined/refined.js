const body = document.body
const screens = ['main', 'playlists', 'playlist-detail', 'fallback']
const panels = ['queue', 'library', 'playlists']

function showScreen(name) {
  body.dataset.screen = name
  document.querySelectorAll('[data-screen-only]').forEach((el) => {
    el.hidden = !el.dataset.screenOnly.split(' ').includes(name)
  })
  document.querySelectorAll('[data-screen-link]').forEach((el) => {
    el.classList.toggle('active', el.dataset.screenLink === name)
  })
  if (name === 'queue') openPanel('queue')
  else closeDrawers()
}

function closeDrawers() {
  panels.forEach((name) => {
    const panel = document.querySelector(`[data-panel="${name}"].queue-drawer`)
    if (panel) panel.hidden = true
  })
  document.querySelector('.drawer-scrim').hidden = true
}

function openPanel(name) {
  closeDrawers()
  const panel = document.querySelector(`[data-panel="${name}"].queue-drawer`)
  if (panel) panel.hidden = false
  document.querySelector('.drawer-scrim').hidden = false
  document.querySelectorAll('[data-queue-tab]').forEach((tab) => {
    tab.classList.toggle('active', tab.dataset.queueTab === (name === 'library' ? 'library' : name === 'playlists' ? 'playlists' : 'current'))
  })
}

let toastTimer
function toast(message) {
  const el = document.getElementById('toast')
  el.textContent = message
  el.hidden = false
  clearTimeout(toastTimer)
  toastTimer = setTimeout(() => { el.hidden = true }, 1800)
}

document.addEventListener('click', (event) => {
  const open = event.target.closest('[data-open]')
  const close = event.target.closest('[data-close]')
  const screen = event.target.closest('[data-screen-link]')
  const tab = event.target.closest('[data-queue-tab]')
  const play = event.target.closest('[data-play]')
  const feedback = event.target.closest('[data-toast]')

  if (screen) {
    showScreen(screen.dataset.screenLink)
    if (screen.dataset.screenLink === 'artwork') {
      document.querySelector('[data-panel="artwork"]').hidden = false
    } else {
      document.querySelector('[data-panel="artwork"]').hidden = true
    }
    return
  }
  if (open) {
    const name = open.dataset.open
    if (screens.includes(name)) showScreen(name)
    else if (['artwork', 'playlist-picker', 'playlist-form', 'track-menu'].includes(name)) {
      document.querySelectorAll('.modal-backdrop, .track-popover').forEach((modal) => { modal.hidden = true })
      document.querySelector(`[data-panel="${name}"]`).hidden = false
    } else openPanel(name)
    return
  }
  if (close) {
    const name = close.dataset.close
    const modal = document.querySelector(`[data-panel="${name}"].modal-backdrop`)
    if (modal) modal.hidden = true
    else if (name === 'artwork') document.querySelector('[data-panel="artwork"]').hidden = true
    else closeDrawers()
    return
  }
  if (tab) {
    openPanel(tab.dataset.queueTab)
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
  if (event.key === 'Escape') {
    document.querySelector('[data-panel="artwork"]').hidden = true
    closeDrawers()
  }
})

const params = new URLSearchParams(location.search)
showScreen(params.get('screen') || 'main')
if (params.get('panel')) openPanel(params.get('panel'))
if (params.get('artwork') === '1') document.querySelector('[data-panel="artwork"]').hidden = false
if (params.get('bare') === '1') body.classList.add('bare')
