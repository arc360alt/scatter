import { create } from 'zustand'
import { set as idbSet } from 'idb-keyval'
import { api, ApiError, onUnauthorized, setAuthToken } from '../lib/api'
import { getDeviceId, getDeviceLabel } from '../lib/deviceId'
import { workspaceImageIds } from '../lib/cardText'
import { loadImageBlob, saveImageBlobWithId } from '../lib/imageStore'
import { blankWorkspace, loadWorkspace, storageKey, useWorkspaceStore } from './workspace'
import { useWorkspaceRegistry } from './workspaceRegistry'
import { useSettingsStore } from './settings'
import { useToastStore } from './toast'
import type { Workspace } from '../types'

/** Fallback until the server reports its actual cap via /usage. */
const DEFAULT_QUOTA_CAP_BYTES = 12 * 1024 * 1024

export interface CloudUser {
  id: string
  email: string
}

export interface CloudSession {
  token: string
  user: CloudUser
}

interface CloudWorkspaceRow {
  id: string
  user_id: string
  client_workspace_id: string
  name: string
  data: Workspace
  device_id: string | null
  updated_at: string
}

export interface DeviceRow {
  id: string
  user_id: string
  device_id: string
  label: string
  revoked_at: string | null
  last_seen_at: string
  created_at: string
}

export interface WorkspaceConflict {
  workspaceId: string
  workspaceName: string
  local: Workspace
  cloud: Workspace
  localCardCount: number
  cloudCardCount: number
  cloudUpdatedAt: string
}

interface CloudState {
  session: CloudSession | null
  authLoading: boolean
  authError: string | null
  usageBytes: number
  quotaBytes: number
  quotaExceeded: boolean
  devices: DeviceRow[]
  conflict: WorkspaceConflict | null
  syncing: boolean
  saving: boolean
  loadingWorkspace: boolean
  /** Manual save/load buttons are capped to once a minute each, so mashing them
   * can't spam the server. */
  saveOnCooldown: boolean
  loadOnCooldown: boolean
  /** Whether the active workspace has changes since its last successful cloud push -
   * drives the "unsaved changes" close-tab warning and the save button's pending dot. */
  hasUnsavedChanges: boolean

  init: () => Promise<void>
  signUp: (email: string, password: string) => Promise<void>
  signIn: (email: string, password: string) => Promise<void>
  signOut: () => Promise<void>
  deleteAccount: () => Promise<void>
  resolveConflict: (choice: 'local' | 'cloud') => Promise<void>
  kickDevice: (deviceRowId: string) => Promise<void>
  refreshUsage: () => Promise<void>
  refreshDevices: () => Promise<void>
  /** Manual "save" button - force-pushes the active workspace right now. */
  saveNow: () => Promise<void>
  /** Manual "load" button - checks the cloud for the active workspace, pulling it
   * down if there's nothing local-side to conflict with, or raising the same
   * conflict prompt as auto-sync if the two have diverged. */
  loadNow: () => Promise<void>
}

// ---------------------------------------------------------------------------
// Session persistence - the bearer token lives in localStorage so a reload
// stays signed in. It only grants access to this user's synced data.
// ---------------------------------------------------------------------------

const SESSION_KEY = 'scatter-cloud-session'

function loadStoredSession(): CloudSession | null {
  try {
    const raw = localStorage.getItem(SESSION_KEY)
    if (!raw) return null
    const parsed = JSON.parse(raw) as CloudSession
    return parsed?.token && parsed.user?.id ? parsed : null
  } catch {
    return null
  }
}

function storeSession(session: CloudSession | null) {
  try {
    if (session) localStorage.setItem(SESSION_KEY, JSON.stringify(session))
    else localStorage.removeItem(SESSION_KEY)
  } catch {
    // localStorage unavailable - the session just won't survive a reload
  }
}

function isQuotaError(err: unknown): boolean {
  return err instanceof ApiError && err.code === 'quota_exceeded'
}

const uploadedImageIds = new Set<string>()

function cardCount(workspace: Workspace): number {
  return workspace.cards.length
}

async function pushImagesForWorkspace(workspace: Workspace) {
  const ids = workspaceImageIds(workspace.cards)
  for (const id of ids) {
    if (uploadedImageIds.has(id)) continue
    const blob = await loadImageBlob(id)
    if (!blob) continue
    try {
      await api(`/images/${encodeURIComponent(id)}`, { method: 'PUT', body: blob })
      uploadedImageIds.add(id)
    } catch (err) {
      if (isQuotaError(err)) {
        useCloudStore.setState({ quotaExceeded: true })
        return
      }
    }
  }
}

async function pullImagesForWorkspace(workspace: Workspace) {
  const ids = workspaceImageIds(workspace.cards)
  for (const id of ids) {
    const existing = await loadImageBlob(id)
    if (existing) {
      uploadedImageIds.add(id)
      continue
    }
    try {
      const blob = await api<Blob>(`/images/${encodeURIComponent(id)}`, { as: 'blob' })
      await saveImageBlobWithId(id, blob)
      uploadedImageIds.add(id)
    } catch {
      // missing on the server too, or a network blip - picked up again on the next sync
    }
  }
}

async function pushWorkspaceNow(clientWorkspaceId: string) {
  const state = useCloudStore.getState()
  if (!state.session || state.quotaExceeded) return
  const meta = useWorkspaceRegistry.getState().workspaces.find((w) => w.id === clientWorkspaceId)
  if (!meta) return

  const wsState = useWorkspaceStore.getState()
  const isActive = wsState.currentWorkspaceId === clientWorkspaceId
  const data: Workspace = isActive
    ? wsState.snapshot()
    : await loadWorkspace(clientWorkspaceId, blankWorkspace)

  try {
    await api(`/workspaces/${encodeURIComponent(clientWorkspaceId)}`, {
      method: 'PUT',
      json: { name: meta.name, data },
    })
  } catch (err) {
    if (isQuotaError(err)) useCloudStore.setState({ quotaExceeded: true })
    return
  }

  if (isActive) useCloudStore.setState({ hasUnsavedChanges: false })
  await pushImagesForWorkspace(data)
  void useCloudStore.getState().refreshUsage()
}

async function deleteCloudWorkspace(clientWorkspaceId: string) {
  if (!useCloudStore.getState().session) return
  try {
    await api(`/workspaces/${encodeURIComponent(clientWorkspaceId)}`, { method: 'DELETE' })
  } catch {
    return
  }
  void useCloudStore.getState().refreshUsage()
}

async function pullNewWorkspace(row: CloudWorkspaceRow) {
  await idbSet(storageKey(row.client_workspace_id), { workspace: row.data, savedAt: Date.now() })
  useWorkspaceRegistry.getState().adoptCloudWorkspace(row.client_workspace_id, row.name)
  await pullImagesForWorkspace(row.data)
}

function raiseConflict(workspaceId: string, workspaceName: string, local: Workspace, cloudRow: CloudWorkspaceRow) {
  useCloudStore.setState({
    conflict: {
      workspaceId,
      workspaceName,
      local,
      cloud: cloudRow.data,
      localCardCount: cardCount(local),
      cloudCardCount: cardCount(cloudRow.data),
      cloudUpdatedAt: cloudRow.updated_at,
    },
  })
}

async function syncAllWorkspaces() {
  if (!useCloudStore.getState().session) return
  useCloudStore.setState({ syncing: true })

  try {
    let rows: CloudWorkspaceRow[]
    try {
      rows = await api<CloudWorkspaceRow[]>('/workspaces')
    } catch {
      return // offline / server down - try again on the next sync
    }
    const localMetas = useWorkspaceRegistry.getState().workspaces
    const cloudById = new Map(rows.map((r) => [r.client_workspace_id, r]))
    const localIds = new Set(localMetas.map((m) => m.id))

    for (const row of rows) {
      if (!localIds.has(row.client_workspace_id)) {
        await pullNewWorkspace(row)
      }
    }

    for (const meta of localMetas) {
      const cloudRow = cloudById.get(meta.id)
      if (!cloudRow) {
        await pushWorkspaceNow(meta.id)
        continue
      }
      if (useCloudStore.getState().conflict) continue // one at a time; picked up again on next sync

      const localData = await loadWorkspace(meta.id, blankWorkspace)
      const same = JSON.stringify(localData) === JSON.stringify(cloudRow.data)
      if (same) continue

      raiseConflict(meta.id, meta.name, localData, cloudRow)
    }

    void useCloudStore.getState().refreshUsage()
  } finally {
    useCloudStore.setState({ syncing: false })
  }
}

/** Manual "load" - checks just the active workspace against the cloud, on demand. */
async function checkCloudForActiveWorkspace() {
  if (!useCloudStore.getState().session) return
  const workspaceId = useWorkspaceStore.getState().currentWorkspaceId
  const meta = useWorkspaceRegistry.getState().workspaces.find((w) => w.id === workspaceId)
  if (!meta) return

  let cloudRow: CloudWorkspaceRow
  try {
    cloudRow = await api<CloudWorkspaceRow>(`/workspaces/${encodeURIComponent(workspaceId)}`)
  } catch (err) {
    if (err instanceof ApiError && err.status === 404) {
      // Nothing on the cloud for this workspace yet - push it up rather than "load" nothing.
      await pushWorkspaceNow(workspaceId)
    } else if (err instanceof ApiError && err.status !== 401) {
      useToastStore.getState().show(err.message)
    }
    return
  }

  const wsState = useWorkspaceStore.getState()
  const localData: Workspace = wsState.snapshot()
  const same = JSON.stringify(localData) === JSON.stringify(cloudRow.data)
  if (same) return

  raiseConflict(workspaceId, meta.name, localData, cloudRow)
}

const MANUAL_SYNC_COOLDOWN_MS = 60_000
let saveCooldownTimer: ReturnType<typeof setTimeout> | null = null
let loadCooldownTimer: ReturnType<typeof setTimeout> | null = null
let saveCooldownEndsAt = 0
let loadCooldownEndsAt = 0

// Started the instant a manual save/load fires (not after it resolves), so a
// rapid double-click on a fast request is caught by the same guard the first
// click set, capping each button to at most one request a minute.
function startSaveCooldown() {
  saveCooldownEndsAt = Date.now() + MANUAL_SYNC_COOLDOWN_MS
  useCloudStore.setState({ saveOnCooldown: true })
  if (saveCooldownTimer) clearTimeout(saveCooldownTimer)
  saveCooldownTimer = setTimeout(() => useCloudStore.setState({ saveOnCooldown: false }), MANUAL_SYNC_COOLDOWN_MS)
}

function startLoadCooldown() {
  loadCooldownEndsAt = Date.now() + MANUAL_SYNC_COOLDOWN_MS
  useCloudStore.setState({ loadOnCooldown: true })
  if (loadCooldownTimer) clearTimeout(loadCooldownTimer)
  loadCooldownTimer = setTimeout(() => useCloudStore.setState({ loadOnCooldown: false }), MANUAL_SYNC_COOLDOWN_MS)
}

function remainingCooldownSeconds(endsAt: number): number {
  return Math.max(1, Math.ceil((endsAt - Date.now()) / 1000))
}

// Device heartbeat: refreshes "last seen" on startup and every minute. Kicking a
// device deletes its session server-side, so the next heartbeat comes back 401 and
// the onUnauthorized handler below signs this device out locally.
let heartbeatTimer: ReturnType<typeof setInterval> | null = null

function stopHeartbeat() {
  if (heartbeatTimer) {
    clearInterval(heartbeatTimer)
    heartbeatTimer = null
  }
}

async function sendHeartbeat() {
  try {
    await api('/devices/heartbeat', { method: 'POST', json: { label: getDeviceLabel() } })
  } catch {
    // 401s are handled by onUnauthorized; anything else is just a missed beat
  }
}

function startHeartbeat() {
  stopHeartbeat()
  heartbeatTimer = setInterval(() => void sendHeartbeat(), 60_000)
}

// Auto-save: pushes the active workspace on an interval (configurable in
// Settings, 2-60 min, default 5), but only if it's actually changed since the
// last push - this is what keeps normal editing from generating constant
// network requests. Manual save/load and the beforeunload warning cover the
// gap between "changed" and "the timer got around to it."
let autoSaveTimer: ReturnType<typeof setInterval> | null = null

function stopAutoSaveTimer() {
  if (autoSaveTimer) {
    clearInterval(autoSaveTimer)
    autoSaveTimer = null
  }
}

function startAutoSaveTimer() {
  stopAutoSaveTimer()
  if (!useSettingsStore.getState().cloudAutoSaveEnabled) return
  const minutes = useSettingsStore.getState().cloudAutoSaveIntervalMinutes
  autoSaveTimer = setInterval(
    () => {
      if (useCloudStore.getState().hasUnsavedChanges) {
        void pushWorkspaceNow(useWorkspaceStore.getState().currentWorkspaceId)
      }
    },
    minutes * 60 * 1000
  )
}

// App.tsx kicks off cloud init and workspace-registry init in parallel, so the
// registry (which syncAllWorkspaces reads from) might not be hydrated yet.
function waitForRegistryHydrated(): Promise<void> {
  if (useWorkspaceRegistry.getState().hydrated) return Promise.resolve()
  return new Promise((resolve) => {
    const unsubscribe = useWorkspaceRegistry.subscribe((state) => {
      if (state.hydrated) {
        unsubscribe()
        resolve()
      }
    })
  })
}

async function handleSignedIn() {
  await sendHeartbeat()
  if (!useCloudStore.getState().session) return // kicked/expired while starting up
  startHeartbeat()
  startAutoSaveTimer()
  await useCloudStore.getState().refreshDevices()
  await useCloudStore.getState().refreshUsage()
  await waitForRegistryHydrated()
  void syncAllWorkspaces()
}

/** Clears everything session-related on this device, without talking to the server. */
function clearLocalSession() {
  stopHeartbeat()
  stopAutoSaveTimer()
  if (saveCooldownTimer) clearTimeout(saveCooldownTimer)
  if (loadCooldownTimer) clearTimeout(loadCooldownTimer)
  setAuthToken(null)
  storeSession(null)
  uploadedImageIds.clear()
  useCloudStore.setState({
    session: null,
    devices: [],
    usageBytes: 0,
    quotaExceeded: false,
    conflict: null,
    hasUnsavedChanges: false,
    saveOnCooldown: false,
    loadOnCooldown: false,
  })
}

onUnauthorized(() => {
  if (!useCloudStore.getState().session) return
  clearLocalSession()
  useToastStore.getState().show('You were signed out of cloud sync on this device.')
})

async function authenticate(path: '/auth/signup' | '/auth/login', email: string, password: string) {
  useCloudStore.setState({ authLoading: true, authError: null })
  try {
    const session = await api<CloudSession>(path, {
      method: 'POST',
      json: { email, password, device_id: getDeviceId(), device_label: getDeviceLabel() },
    })
    setAuthToken(session.token)
    storeSession(session)
    useCloudStore.setState({ session, authLoading: false })
    void handleSignedIn()
  } catch (err) {
    useCloudStore.setState({
      authLoading: false,
      authError: err instanceof Error ? err.message : 'Something went wrong.',
    })
  }
}

export const useCloudStore = create<CloudState>((set, get) => ({
  session: null,
  authLoading: false,
  authError: null,
  usageBytes: 0,
  quotaBytes: DEFAULT_QUOTA_CAP_BYTES,
  quotaExceeded: false,
  devices: [],
  conflict: null,
  syncing: false,
  saving: false,
  loadingWorkspace: false,
  saveOnCooldown: false,
  loadOnCooldown: false,
  hasUnsavedChanges: false,

  init: async () => {
    const stored = loadStoredSession()
    if (!stored) return
    setAuthToken(stored.token)
    set({ session: stored })
    // A 401 here (expired / kicked while away) signs out via onUnauthorized; if the
    // server is just unreachable, stay signed in and let later requests retry.
    try {
      const { user } = await api<{ user: CloudUser }>('/auth/me')
      const session = { token: stored.token, user }
      storeSession(session)
      set({ session })
    } catch {
      if (!get().session) return
    }
    void handleSignedIn()
  },

  signUp: (email, password) => authenticate('/auth/signup', email, password),

  signIn: (email, password) => authenticate('/auth/login', email, password),

  signOut: async () => {
    if (get().session) {
      try {
        await api('/auth/logout', { method: 'POST' })
      } catch {
        // already invalid or server unreachable - signing out locally either way
      }
    }
    clearLocalSession()
  },

  deleteAccount: async () => {
    if (!get().session) return
    try {
      await api('/account', { method: 'DELETE' })
    } catch (err) {
      if (err instanceof ApiError && err.status !== 401) {
        useToastStore.getState().show(`Couldn't delete your account: ${err.message}`)
        return
      }
    }
    clearLocalSession()
  },

  resolveConflict: async (choice) => {
    const conflict = get().conflict
    if (!conflict || !get().session) return

    if (choice === 'local') {
      await pushWorkspaceNow(conflict.workspaceId)
    } else {
      await idbSet(storageKey(conflict.workspaceId), { workspace: conflict.cloud, savedAt: Date.now() })
      if (useWorkspaceStore.getState().currentWorkspaceId === conflict.workspaceId) {
        useWorkspaceStore.getState().hydrate(conflict.cloud, conflict.workspaceId)
      }
      await pullImagesForWorkspace(conflict.cloud)
    }

    set({ conflict: null, hasUnsavedChanges: false })
    void syncAllWorkspaces()
  },

  kickDevice: async (deviceRowId) => {
    if (!get().session) return
    try {
      await api(`/devices/${encodeURIComponent(deviceRowId)}/revoke`, { method: 'POST' })
    } catch (err) {
      if (err instanceof ApiError && err.status !== 401) useToastStore.getState().show(err.message)
    }
    void get().refreshDevices()
  },

  refreshUsage: async () => {
    if (!get().session) return
    try {
      const { bytes_used, cap_bytes } = await api<{ bytes_used: number; cap_bytes: number }>('/usage')
      set({ usageBytes: bytes_used, quotaBytes: cap_bytes, quotaExceeded: bytes_used >= cap_bytes })
    } catch {
      // keep the last known value
    }
  },

  refreshDevices: async () => {
    if (!get().session) return
    try {
      set({ devices: await api<DeviceRow[]>('/devices') })
    } catch {
      // keep the last known list
    }
  },

  saveNow: async () => {
    if (!get().session) return
    if (get().saveOnCooldown) {
      useToastStore
        .getState()
        .show(`Saving is limited to once a minute - try again in ${remainingCooldownSeconds(saveCooldownEndsAt)}s.`)
      return
    }
    startSaveCooldown()
    set({ saving: true })
    try {
      await pushWorkspaceNow(useWorkspaceStore.getState().currentWorkspaceId)
    } finally {
      set({ saving: false })
    }
  },

  loadNow: async () => {
    if (!get().session) return
    if (get().loadOnCooldown) {
      useToastStore
        .getState()
        .show(`Loading is limited to once a minute - try again in ${remainingCooldownSeconds(loadCooldownEndsAt)}s.`)
      return
    }
    startLoadCooldown()
    set({ loadingWorkspace: true })
    try {
      await checkCloudForActiveWorkspace()
    } finally {
      set({ loadingWorkspace: false })
    }
  },
}))

// Restart (or stop) the auto-save timer whenever it's toggled or its interval changes.
useSettingsStore.subscribe((state, prevState) => {
  if (
    state.cloudAutoSaveIntervalMinutes === prevState.cloudAutoSaveIntervalMinutes &&
    state.cloudAutoSaveEnabled === prevState.cloudAutoSaveEnabled
  ) {
    return
  }
  if (useCloudStore.getState().session) startAutoSaveTimer()
})

// Warn before closing/reloading the tab if the active workspace hasn't been
// pushed to the cloud yet - local IndexedDB persistence is unaffected either way.
if (typeof window !== 'undefined') {
  window.addEventListener('beforeunload', (e) => {
    if (useCloudStore.getState().session && useCloudStore.getState().hasUnsavedChanges) {
      e.preventDefault()
      e.returnValue = ''
    }
  })
}

// Marks the active workspace dirty on real edits (not on switching to a
// different workspace, which loads fresh data that isn't "unsaved").
useWorkspaceStore.subscribe((state, prevState) => {
  if (state.currentWorkspaceId !== prevState.currentWorkspaceId) return
  if (state.cards === prevState.cards && state.viewport === prevState.viewport && state.connectors === prevState.connectors)
    return
  if (!useCloudStore.getState().hasUnsavedChanges) useCloudStore.setState({ hasUnsavedChanges: true })
})

// Mirror workspace create/rename/delete to the cloud when signed in, and flush
// the outgoing workspace's pending changes (if any) when switching away from it.
let prevWorkspaceNames = new Map<string, string>()
let prevActiveId = ''
useWorkspaceRegistry.subscribe((state) => {
  const signedIn = Boolean(useCloudStore.getState().session)

  if (state.activeId !== prevActiveId) {
    const outgoingId = prevActiveId
    prevActiveId = state.activeId
    if (signedIn && outgoingId && useCloudStore.getState().hasUnsavedChanges) {
      void pushWorkspaceNow(outgoingId)
    }
    useCloudStore.setState({ hasUnsavedChanges: false })
  }

  const nextNames = new Map(state.workspaces.map((w) => [w.id, w.name]))
  if (!signedIn) {
    prevWorkspaceNames = nextNames
    return
  }
  for (const [id, name] of nextNames) {
    if (prevWorkspaceNames.get(id) !== name) void pushWorkspaceNow(id) // created, imported, adopted, or renamed
  }
  for (const id of prevWorkspaceNames.keys()) {
    if (!nextNames.has(id)) void deleteCloudWorkspace(id) // deleted locally
  }
  prevWorkspaceNames = nextNames
})
