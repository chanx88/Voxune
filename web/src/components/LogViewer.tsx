import { useEffect, useRef } from 'react'
import { useI18n } from '@/i18n'

interface Props {
  content: string
  height?: number
}

const epochPat = /^.*====> *Epoch:/

function getLineColor(line: string): string {
  if (line.includes('Error') || line.includes('error') || line.startsWith('Traceback') || line.startsWith('  File ')) return 'var(--color-error)'
  if (epochPat.test(line)) return 'var(--color-success)'
  if (line.startsWith('✓') || line.includes('完成') || line.includes('done')) return 'var(--color-success)'
  if (line.startsWith('[') && line.includes(']')) return 'var(--color-primary-hover)'
  return 'var(--color-log-text)'
}

export default function LogViewer({ content, height = 300 }: Props) {
  const { t } = useI18n()
  const ref = useRef<HTMLDivElement>(null)

  useEffect(() => {
    if (ref.current) ref.current.scrollTop = ref.current.scrollHeight
  }, [content])

  const lines = content ? content.split('\n') : []

  return (
    <div
      ref={ref}
      style={{
        height,
        overflowY: 'auto',
        background: 'var(--color-log-bg)',
        borderRadius: 8,
        padding: '10px 14px',
        fontFamily: "var(--font-mono, 'JetBrains Mono', 'Fira Code', Menlo, monospace)",
        fontSize: 11.5,
        lineHeight: 1.65,
        border: '1px solid var(--color-border-subtle)',
      }}
    >
      {lines.length > 0 ? (
        lines.map((line, i) => {
          const isEpoch = epochPat.test(line)
          return (
            <div key={i}>
              {isEpoch && i > 0 && <div style={{ borderTop: '1px solid var(--color-border-subtle)', margin: '5px 0 3px' }} />}
              <div
                style={{
                  color: getLineColor(line),
                  fontWeight: isEpoch ? 600 : 400,
                  background: isEpoch ? 'rgba(34,197,94,0.05)' : 'transparent',
                  paddingLeft: isEpoch ? 6 : 0,
                  borderRadius: 3,
                }}
              >
                {line || '\u00a0'}
              </div>
            </div>
          )
        })
      ) : (
        <div style={{ color: 'var(--color-text-tertiary)', fontSize: 12, fontStyle: 'italic' }}>{t('log.empty')}</div>
      )}
    </div>
  )
}
