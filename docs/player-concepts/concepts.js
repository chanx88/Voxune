const concepts = [
  { id: 'cinema', number: '01', name: '氛围封面影院' },
  { id: 'vinyl', number: '02', name: '黑胶唱片行' },
  { id: 'type', number: '03', name: '全屏逐字歌词' },
  { id: 'studio', number: '04', name: '作品管理工作台' },
  { id: 'gallery', number: '05', name: '封面陈列馆' },
]

const params = new URLSearchParams(location.search)
const requested = params.get('concept') || document.body.dataset.concept || 'cinema'
const initial = concepts.find((item) => item.id === requested) || concepts[0]
document.body.dataset.concept = initial.id
if (params.get('bare') === '1') document.body.classList.add('bare')
document.getElementById('concept-label').textContent = `${initial.number} / 05 · ${initial.name}`
document.title = `${initial.name} · Voxune 播放器设计稿`

const dots = document.getElementById('concept-dots')
if (dots) {
  concepts.forEach((item) => {
    const link = document.createElement('a')
    link.href = `player.html?concept=${item.id}`
    link.title = `${item.number} ${item.name}`
    link.className = item.id === initial.id ? 'active' : ''
    dots.appendChild(link)
  })
}

// The five sections share one HTML file; show only the requested design.
document.querySelectorAll('.concept').forEach((section) => {
  section.hidden = section.dataset.view !== initial.id
})

// Static waveform generated once for the workbench concept.
const waveform = document.getElementById('waveform')
if (waveform) {
  const heights = [22, 35, 54, 31, 67, 43, 76, 48, 29, 60, 83, 45, 34, 69, 52, 88, 61, 38, 74, 47, 27, 57, 79, 42, 65, 31, 52, 73, 44, 25, 58, 37, 68, 46, 29, 54, 72, 39, 23, 48, 63, 34, 55, 28, 43, 61, 37, 24, 46, 32, 53, 27]
  heights.forEach((height, index) => {
    const bar = document.createElement('i')
    bar.style.setProperty('--h', `${height}%`)
    if (index / heights.length < 0.38) bar.className = 'played'
    waveform.appendChild(bar)
  })
}

// Design-only play/pause state, not functional audio.
document.querySelectorAll('[data-play]').forEach((button) => {
  button.addEventListener('click', () => {
    const playing = document.body.classList.toggle('is-playing')
    document.querySelectorAll('[data-play] use').forEach((use) => {
      use.setAttribute('href', playing ? '#i-pause' : '#i-play')
    })
  })
})

document.addEventListener('keydown', (event) => {
  if (event.target instanceof HTMLInputElement) return
  const index = concepts.findIndex((item) => item.id === initial.id)
  if (event.key === 'ArrowRight' && index < concepts.length - 1) location.href = `player.html?concept=${concepts[index + 1].id}`
  if (event.key === 'ArrowLeft' && index > 0) location.href = `player.html?concept=${concepts[index - 1].id}`
  if (event.key.toLowerCase() === 'b') document.body.classList.toggle('bare')
})
