import type {
  AccountView,
  AdvPermissionResult,
  ApiErrorBody,
  AuthResponse,
  AuthStatusResponse,
  CreateAccountRequest,
  CreateTaskRequest,
  CreateTaskResponse,
  DanmakuPatch,
  DanmakuTask,
  HealthResponse,
  InteractionReply,
  JobEventEnvelope,
  ParseXmlPreviewResponse,
  ParseXmlRequest,
  SseInitialSnapshot,
  StartTaskRequest,
  TaskItemsPage,
  TaskView,
  UpdateAccountRequest,
  UpdateTaskRequest,
  UserInfo,
  VerifyAccountResponse,
  VideoInfo,
  JobRuntimeSnapshot,
} from './types'

const normalizedBase = import.meta.env.BASE_URL.replace(/\/+$/, '')
export const API_BASE = (import.meta.env.VITE_API_BASE || `${normalizedBase}/api`).replace(
  /\/+$/,
  '',
)

export class ApiClientError extends Error {
  status: number
  code: string

  constructor(status: number, code: string, message: string) {
    super(message)
    this.name = 'ApiClientError'
    this.status = status
    this.code = code
  }
}

type TokenGetter = () => string | null
type UnauthorizedHandler = () => void

let getTokenFn: TokenGetter = () => null
let onUnauthorizedFn: UnauthorizedHandler = () => {}

export function configureApiAuth(getter: TokenGetter, onUnauthorized: UnauthorizedHandler) {
  getTokenFn = getter
  onUnauthorizedFn = onUnauthorized
}

interface RequestOptions {
  method?: string
  body?: unknown
  auth?: boolean
  suppressUnauthorizedRedirect?: boolean
}

async function request<T>(path: string, opts: RequestOptions = {}): Promise<T> {
  const { method = 'GET', body, auth = true, suppressUnauthorizedRedirect = false } = opts
  const headers: Record<string, string> = {}

  if (body !== undefined) {
    headers['Content-Type'] = 'application/json'
  }
  if (auth) {
    const token = getTokenFn()
    if (token) {
      headers.Authorization = `Bearer ${token}`
    }
  }

  let resp: Response
  try {
    resp = await fetch(`${API_BASE}${path}`, {
      method,
      headers,
      body: body !== undefined ? JSON.stringify(body) : undefined,
    })
  } catch (err) {
    throw new ApiClientError(0, 'NETWORK', err instanceof Error ? err.message : '网络请求失败')
  }

  if (resp.status === 204) {
    return undefined as T
  }

  const contentType = resp.headers.get('content-type') || ''
  const isJson = contentType.includes('application/json')

  if (!resp.ok) {
    let code = `HTTP_${resp.status}`
    let message = `请求失败 (HTTP ${resp.status})`
    if (isJson) {
      try {
        const errBody = (await resp.json()) as Partial<ApiErrorBody>
        if (errBody.code) code = errBody.code
        if (errBody.message) message = errBody.message
      } catch {
        // ignore JSON parse error on error response
      }
    } else {
      const text = (await resp.text().catch(() => '')).trim()
      if (text) message = text.slice(0, 200)
    }

    if (resp.status === 401 && auth && !suppressUnauthorizedRedirect) {
      onUnauthorizedFn()
    }
    throw new ApiClientError(resp.status, code, message)
  }

  if (isJson) {
    return (await resp.json()) as T
  }
  return (await resp.text()) as unknown as T
}

export const api = {
  // 1. 健康检查与认证
  health: () => request<HealthResponse>('/health', { auth: false }),
  authStatus: () => request<AuthStatusResponse>('/auth/status', { auth: false }),
  register: (username: string, password: string) =>
    request<AuthResponse>('/auth/register', {
      method: 'POST',
      body: { username, password },
      auth: false,
    }),
  login: (username: string, password: string) =>
    request<AuthResponse>('/auth/login', {
      method: 'POST',
      body: { username, password },
      auth: false,
    }),
  me: () => request<UserInfo>('/auth/me'),
  changePassword: (current_password: string, new_password: string) =>
    request<void>('/auth/password', {
      method: 'POST',
      body: { current_password, new_password },
    }),

  // 2. B 站账号管理
  listAccounts: () => request<AccountView[]>('/accounts'),
  getAccount: (id: string) => request<AccountView>(`/accounts/${encodeURIComponent(id)}`),
  createAccount: (payload: CreateAccountRequest) =>
    request<AccountView>('/accounts', { method: 'POST', body: payload }),
  updateAccount: (id: string, payload: UpdateAccountRequest) =>
    request<AccountView>(`/accounts/${encodeURIComponent(id)}`, {
      method: 'PATCH',
      body: payload,
    }),
  deleteAccount: (id: string) =>
    request<void>(`/accounts/${encodeURIComponent(id)}`, { method: 'DELETE' }),
  verifyAccount: (id: string) =>
    request<VerifyAccountResponse>(`/accounts/${encodeURIComponent(id)}/verify`, {
      method: 'POST',
    }),

  // 3. 预检工具
  parseXml: (payload: ParseXmlRequest) =>
    request<ParseXmlPreviewResponse>('/tools/parse-xml', { method: 'POST', body: payload }),
  queryVideo: (bvid: string, accountId?: string) => {
    const params = new URLSearchParams({ bvid })
    if (accountId) params.set('account_id', accountId)
    return request<VideoInfo>(`/tools/video?${params.toString()}`)
  },
  checkAdvPermission: (account_id: string, cid: number) =>
    request<AdvPermissionResult>('/tools/adv-permission', {
      method: 'POST',
      body: { account_id, cid },
    }),

  // 4. 任务 CRUD 与弹幕条目
  listTasks: () => request<TaskView[]>('/tasks'),
  createTask: (payload: CreateTaskRequest) =>
    request<CreateTaskResponse>('/tasks', { method: 'POST', body: payload }),
  getTask: (id: string) => request<TaskView>(`/tasks/${encodeURIComponent(id)}`),
  updateTask: (id: string, payload: UpdateTaskRequest) =>
    request<TaskView>(`/tasks/${encodeURIComponent(id)}`, { method: 'PATCH', body: payload }),
  deleteTask: (id: string) =>
    request<void>(`/tasks/${encodeURIComponent(id)}`, { method: 'DELETE' }),
  listTaskItems: (id: string, status = 'all', offset = 0, limit = 50) => {
    const params = new URLSearchParams({
      status,
      offset: String(offset),
      limit: String(limit),
    })
    return request<TaskItemsPage>(
      `/tasks/${encodeURIComponent(id)}/items?${params.toString()}`,
    )
  },
  updateTaskItem: (id: string, itemId: number, patch: DanmakuPatch) =>
    request<DanmakuTask>(`/tasks/${encodeURIComponent(id)}/items/${itemId}`, {
      method: 'PATCH',
      body: patch,
    }),

  // 5. 运行控制与挂起交互
  startTask: (id: string, payload: StartTaskRequest) =>
    request<JobRuntimeSnapshot>(`/tasks/${encodeURIComponent(id)}/start`, {
      method: 'POST',
      body: payload,
    }),
  pauseTask: (id: string) =>
    request<void>(`/tasks/${encodeURIComponent(id)}/pause`, { method: 'POST' }),
  resumeTask: (id: string) =>
    request<void>(`/tasks/${encodeURIComponent(id)}/resume`, { method: 'POST' }),
  stopTask: (id: string) =>
    request<void>(`/tasks/${encodeURIComponent(id)}/stop`, { method: 'POST' }),
  updateTaskInterval: (id: string, interval_ms: number) =>
    request<void>(`/tasks/${encodeURIComponent(id)}/interval`, {
      method: 'PATCH',
      body: { interval_ms },
    }),
  submitTaskAction: (id: string, request_id: number, reply: InteractionReply) =>
    request<void>(`/tasks/${encodeURIComponent(id)}/action`, {
      method: 'POST',
      body: { request_id, reply },
    }),
}

export interface TaskSseCallbacks {
  onOpen?: () => void
  onSnapshot: (snap: SseInitialSnapshot) => void
  onEvent: (env: JobEventEnvelope) => void
  onError?: () => void
}

export function openTaskEventsSse(taskId: string, callbacks: TaskSseCallbacks): () => void {
  const token = getTokenFn()
  if (!token) {
    callbacks.onError?.()
    return () => {}
  }

  const url = `${API_BASE}/tasks/${encodeURIComponent(taskId)}/events?token=${encodeURIComponent(token)}`
  const es = new EventSource(url)

  es.onopen = () => {
    callbacks.onOpen?.()
  }

  es.addEventListener('snapshot', (ev) => {
    try {
      const data = JSON.parse((ev as MessageEvent<string>).data) as SseInitialSnapshot
      callbacks.onSnapshot(data)
    } catch {
      // ignore malformed snapshot
    }
  })

  es.addEventListener('send_event', (ev) => {
    try {
      const data = JSON.parse((ev as MessageEvent<string>).data) as JobEventEnvelope
      callbacks.onEvent(data)
    } catch {
      // ignore malformed event
    }
  })

  es.onerror = () => {
    callbacks.onError?.()
  }

  return () => {
    es.close()
  }
}
