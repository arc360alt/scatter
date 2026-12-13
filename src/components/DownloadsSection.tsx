import { useEffect, useState } from 'react'
import { Icon as FontAwesomeIcon } from './Icon'
import { faArrowUpRightFromSquare, faDownload } from '@fortawesome/free-solid-svg-icons'
import { formatBytes } from '../lib/formatBytes'

const REPO = 'arc360alt/Scatter-rs'
const RELEASES_URL = `https://github.com/${REPO}/releases`

type PlatformId = 'windows' | 'macos' | 'linux'

interface Platform {
  id: PlatformId
  label: string
  detail: string
  file: string
}

// The release asset names stay the same from build to build (only the tag changes), so
// GitHub's /releases/latest/download/<name> links always point at the newest build.
const PLATFORMS: Platform[] = [
  { id: 'windows', label: 'Windows', detail: '64-bit', file: 'scatter-windows-x86_64.zip' },
  { id: 'macos', label: 'macOS', detail: 'Apple Silicon (M1 or newer)', file: 'scatter-macos-arm64.zip' },
  { id: 'linux', label: 'Linux', detail: '64-bit', file: 'scatter-linux-x86_64.tar.gz' },
]

function downloadUrl(file: string) {
  return `${RELEASES_URL}/latest/download/${file}`
}

function detectPlatform(): PlatformId | null {
  const nav = navigator as Navigator & { userAgentData?: { platform?: string; mobile?: boolean } }
  if (nav.userAgentData?.mobile) return null
  const hint = `${nav.userAgentData?.platform ?? ''} ${navigator.userAgent}`.toLowerCase()
  if (/android|iphone|ipad|ipod/.test(hint)) return null
  if (hint.includes('win')) return 'windows'
  if (hint.includes('mac')) return 'macos'
  if (hint.includes('linux') || hint.includes('x11')) return 'linux'
  return null
}

interface ReleaseInfo {
  name: string
  publishedAt: string
  sizes: Record<string, number>
}

// Fetched once per page load and shared between openings of the settings modal.
// Only adds the build name, date and file sizes; the download links work without it.
let releasePromise: Promise<ReleaseInfo | null> | null = null

function fetchLatestRelease(): Promise<ReleaseInfo | null> {
  releasePromise ??= fetch(`https://api.github.com/repos/${REPO}/releases/latest`, {
    headers: { Accept: 'application/vnd.github+json' },
  })
    .then((res) => (res.ok ? res.json() : null))
    .then((data: { name?: string; tag_name: string; published_at: string; assets: { name: string; size: number }[] } | null) =>
      data
        ? {
            name: data.name || data.tag_name,
            publishedAt: data.published_at,
            sizes: Object.fromEntries(data.assets.map((a) => [a.name, a.size])),
          }
        : null
    )
    .catch(() => {
      releasePromise = null // let a later opening try again
      return null
    })
  return releasePromise
}

export function DownloadsSection() {
  const [release, setRelease] = useState<ReleaseInfo | null>(null)
  const [current] = useState(detectPlatform)
  const recommended = PLATFORMS.find((p) => p.id === current)

  useEffect(() => {
    let alive = true
    void fetchLatestRelease().then((info) => alive && setRelease(info))
    return () => {
      alive = false
    }
  }, [])

  const sizeOf = (p: Platform) => {
    const size = release?.sizes[p.file]
    return size ? formatBytes(size) : null
  }

  return (
    <section className="settings-section">
      <h3>Desktop app</h3>
      <p className="downloads-intro">
        Scatter is also available as a desktop app. It works with the same account and cloud sync as this browser
        version, and it can open your exported files, so you can switch between them.
      </p>

      {recommended ? (
        <a className="downloads-primary" href={downloadUrl(recommended.file)}>
          <FontAwesomeIcon icon={faDownload} />
          <span>
            <span className="downloads-primary-label">Download for {recommended.label}</span>
            <span className="downloads-primary-meta">
              {[recommended.detail, sizeOf(recommended)].filter(Boolean).join(' · ')}
            </span>
          </span>
        </a>
      ) : (
        <p className="settings-hint">The desktop app is for Windows, macOS, and Linux computers.</p>
      )}

      <div className="downloads-list">
        <h4 className="downloads-list-heading">{recommended ? 'Other platforms' : 'All platforms'}</h4>
        {PLATFORMS.filter((p) => p !== recommended).map((p) => (
          <a key={p.id} className="downloads-row" href={downloadUrl(p.file)}>
            <span>
              <span className="downloads-row-label">{p.label}</span>
              <span className="settings-collapsible-hint">
                {[p.detail, sizeOf(p)].filter(Boolean).join(' · ')}
              </span>
            </span>
            <FontAwesomeIcon icon={faDownload} />
          </a>
        ))}
      </div>

      <p className="downloads-footer settings-collapsible-hint">
        {release && (
          <>
            Latest build: {release.name}, {new Date(release.publishedAt).toLocaleDateString()}
            {' · '}
          </>
        )}
        <a href={RELEASES_URL} target="_blank" rel="noreferrer">
          All releases on GitHub <FontAwesomeIcon icon={faArrowUpRightFromSquare} />
        </a>
      </p>
    </section>
  )
}
