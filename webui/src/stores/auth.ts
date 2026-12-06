import { computed, reactive } from 'vue'
import { api, configureApiAuth } from '../api/client'
import type { AuthResponse, AuthStatusResponse, UserInfo } from '../api/types'

const TOKEN_KEY = 'dmsender_jwt_token'
const EXPIRES_KEY = 'dmsender_jwt_expires'
const USER_KEY = 'dmsender_user_info'

interface AuthState {
  token: string | null
  expiresAt: number
  user: UserInfo | null
  status: AuthStatusResponse | null
  initialized: boolean
}

function loadSavedUser(): UserInfo | null {
  try {
    const raw = localStorage.getItem(USER_KEY)
    return raw ? (JSON.parse(raw) as UserInfo) : null
  } catch {
    return null
  }
}

const state = reactive<AuthState>({
  token: localStorage.getItem(TOKEN_KEY),
  expiresAt: Number(localStorage.getItem(EXPIRES_KEY) || '0'),
  user: loadSavedUser(),
  status: null,
  initialized: false,
})

let unauthorizedCallback: (() => void) | null = null

export function setUnauthorizedRedirect(fn: () => void) {
  unauthorizedCallback = fn
}

export function clearSession() {
  state.token = null
  state.expiresAt = 0
  state.user = null
  localStorage.removeItem(TOKEN_KEY)
  localStorage.removeItem(EXPIRES_KEY)
  localStorage.removeItem(USER_KEY)
}

export function setSession(res: AuthResponse) {
  state.token = res.token
  state.expiresAt = res.expires_at
  state.user = res.user
  localStorage.setItem(TOKEN_KEY, res.token)
  localStorage.setItem(EXPIRES_KEY, String(res.expires_at))
  localStorage.setItem(USER_KEY, JSON.stringify(res.user))
}

configureApiAuth(
  () => state.token,
  () => {
    clearSession()
    unauthorizedCallback?.()
  },
)

export async function refreshAuthStatus(): Promise<AuthStatusResponse> {
  const status = await api.authStatus()
  state.status = status
  return status
}

export async function bootstrapAuth(): Promise<void> {
  if (state.initialized) return
  state.initialized = true

  if (!state.token) return

  // 本地过期预检
  const nowSec = Math.floor(Date.now() / 1000)
  if (state.expiresAt > 0 && state.expiresAt <= nowSec) {
    clearSession()
    return
  }

  try {
    const user = await api.me()
    state.user = user
    localStorage.setItem(USER_KEY, JSON.stringify(user))
  } catch {
    clearSession()
  }
}

export function useAuth() {
  const isAuthenticated = computed(() => Boolean(state.token))
  return {
    state,
    isAuthenticated,
    setSession,
    clearSession,
    refreshAuthStatus,
    bootstrapAuth,
  }
}
