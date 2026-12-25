const body = document.body
const params = new URLSearchParams(location.search)
const screens = Array.from(document.querySelectorAll('[data-screen]'))
const navLinks = Array.from(document.querySelectorAll('[data-screen-link]'))
const screenNames = ['home', 'search', 'tasks', 'detail', 'cover', 'result', 'player', 'states']

if (params.get('bare') === '1') body.classList.add('bare')

function show(name) {
  if (!screenNames.includes(name)) name = 'home'
  screens.forEach((el) => { el.hidden = el.dataset.screen !== name })
  navLinks.forEach((a) => a.classList.toggle('active', a.dataset.screenLink === name))
  body.dataset.screen = name
}

function toast(message) {
  const el = document.getElementById('toast')
  el.textContent = message
  el.hidden = false
  clearTimeout(toast.timer)
  toast.timer = setTimeout(() => { el.hidden = true }, 1800)
}

document.addEventListener('click', (event) => {
  const open = event.target.closest('[data-open]')
  if (open) {
    event.preventDefault()
    show(open.dataset.open)
    return
  }
  const t = event.target.closest('[data-toast]')
  if (t) {
    toast(t.dataset.toast)
    return
  }
  const link = event.target.closest('[data-screen-link]')
  if (link) {
    event.preventDefault()
    const name = link.dataset.screenLink
    history.replaceState(null, '', `?screen=${name}${body.classList.contains('bare') ? '&bare=1' : ''}`)
    show(name)
  }
})

const initial = params.get('screen') || body.dataset.screen || 'home'
show(initial)
const focusState = params.get('state')
if (focusState) {
  const target = document.querySelector(`[data-state="${focusState}"]`)
  if (target) target.style.outline = '1px solid #a78bfa66'
}
