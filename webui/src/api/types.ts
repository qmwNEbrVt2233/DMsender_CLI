// 与 dmsender-core / dmsender-server 的 JSON / SSE 协议严格一一对应

export interface ApiErrorBody {
  code: string
  message: string
}

export interface HealthResponse {
  status: string
  version: string
}

export interface AuthStatusResponse {
  initialized: boolean
  allow_registration: boolean
  can_register: boolean
}

export interface UserInfo {
  id: string
  username: string
  role: 'admin' | 'user' | string
  created_at: number
}

export interface AuthResponse {
  token: string
  expires_at: number
  user: UserInfo
}

export interface AccountProfile {
  mid: number
  uname: string
  face: string
  vip_status: number
}

export interface AccountView {
  id: string
  label: string
  sessdata_hint: string
  bili_mid?: number
  bili_uname?: string
  bili_face?: string
  bili_vip_status?: number
  last_verified_at?: number
  busy_task_id?: string
  created_at: number
  updated_at: number
}

export interface CreateAccountRequest {
  label: string
  sessdata: string
  csrf: string
  verify?: boolean
}

export interface UpdateAccountRequest {
  label?: string
  sessdata?: string
  csrf?: string
  verify?: boolean
}

export interface VerifyAccountResponse {
  account: AccountView
  profile: AccountProfile
}

export interface PageInfo {
  cid: number
  page: number
  part: string
}

export interface VideoInfo {
  bvid: string
  title: string
  pages: PageInfo[]
}

export type VideoTarget =
  | { type: 'bvid_page'; bvid: string; page: number }
  | { type: 'cid'; cid: number }

export interface AdvStateData {
  coins: number
  confirm: number
  accept: boolean
  hasBuy: boolean
}

export type AdvPermissionResult =
  | { status: 'granted'; data: AdvStateData }
  | { status: 'denied'; data: AdvStateData }
  | { status: 'need_re_auth' }
  | { status: 'error'; message: string }

export interface DanmakuReceipt {
  dmid?: number
  dmid_str?: string
}

export type DanmakuStatus =
  | { state: 'pending' }
  | { state: 'sent'; dmid?: number; dmid_str?: string; sent_at: number }
  | { state: 'skipped'; reason: string }
  | { state: 'failed'; code: number; message: string }

export interface DanmakuTask {
  id: number
  mode: number
  msg: string
  progress: number
  color: number
  fontsize: number
  /** 后端在 pending 时会省略此字段 */
  status?: DanmakuStatus
}

export interface DanmakuPatch {
  mode: number
  msg: string
  progress: number
  color: number
  fontsize: number
}

export type SendFrom =
  | { kind: 'last' }
  | { kind: 'beginning' }
  | { kind: 'id'; id: number }

export type AutoRetry =
  | { kind: 'finite'; attempts: number }
  | { kind: 'infinite' }

export type InteractionMode = 'interactive' | 'auto'

export type EngineState =
  | 'idle'
  | 'running'
  | 'paused'
  | 'waiting_for_action'
  | 'finished'
  | 'stopped'

export type StopReason =
  | { reason: 'completed' }
  | { reason: 'no_pending_items' }
  | { reason: 'user_stopped' }
  | { reason: 'action_timeout' }
  | { reason: 'fatal_error'; code: number; message: string }
  | { reason: 're_auth_required'; code: number; message: string }
  | { reason: 'command_channel_closed' }

export interface RunSummary {
  total: number
  sent: number
  skipped: number
  failed: number
  stop_reason: StopReason
}

export type SendError =
  | { kind: 'fatal'; code: number; message: string }
  | { kind: 're_auth'; code: number; message: string }
  | { kind: 'retry'; code: number; message: string }
  | { kind: 'modify'; code: number; message: string }

export type InteractionKind =
  | { kind: 're_auth'; code: number; message: string }
  | { kind: 'modify'; code: number; message: string; danmaku: DanmakuTask }
  | { kind: 'retry_exhausted'; attempts: number; last_code: number; last_message: string }
  | { kind: 'fatal'; code: number; message: string }

export interface InteractionPrompt {
  request_id: number
  danmaku_id: number
  kind: InteractionKind
  timeout_ms?: number
}

export type InteractionReply =
  | { action: 'skip' }
  | { action: 'stop' }
  | { action: 'modify_danmaku'; patch: DanmakuPatch }
  | { action: 'update_credentials'; credentials: { sessdata: string; csrf: string } }
  | { action: 'reload_credentials_and_retry' }
  | { action: 'continue_retry' }
  | { action: 'continue_after_fatal' }

export type SendEvent =
  | { event: 'state_changed'; state: EngineState }
  | {
      event: 'started'
      total: number
      interval_ms: number
      retry_interval_ms: number
      auto_retry: AutoRetry
    }
  | { event: 'item_sending'; id: number; index: number; total: number; mode: number; msg: string }
  | { event: 'item_sent'; id: number; receipt: DanmakuReceipt; was_retried: boolean }
  | {
      event: 'item_retrying'
      id: number
      attempt: number
      max_attempts?: number | null
      code: number
      message: string
      wait_ms: number
    }
  | { event: 'error_reclassified'; id: number; error: SendError }
  | { event: 'item_skipped'; id: number; reason: string }
  | { event: 'item_failed'; id: number; code: number; message: string }
  | { event: 'credentials_updated' }
  | { event: 'interval_updated'; interval_ms: number }
  | { event: 'paused' }
  | { event: 'resumed' }
  | { event: 'waiting_for_action'; prompt: InteractionPrompt }
  | { event: 'interaction_resolved'; request_id: number; danmaku_id: number }
  | { event: 'action_timed_out'; request_id: number; danmaku_id: number }
  | { event: 'warning'; message: string }
  | { event: 'finished'; summary: RunSummary }

export interface JobEventEnvelope {
  seq: number
  timestamp: number
  event: SendEvent
}

export interface JobRuntimeSnapshot {
  task_id: string
  account_id: string
  state: EngineState
  total: number
  sent: number
  skipped: number
  failed: number
  interval_ms: number
  current_item_id?: number
  pending_prompt?: InteractionPrompt
  last_summary?: RunSummary
  last_seq: number
}

export interface SseInitialSnapshot {
  active: boolean
  runtime: JobRuntimeSnapshot
  recent_events: JobEventEnvelope[]
}

export interface TaskView {
  id: string
  account_id: string
  bvid: string
  cid: number
  title: string
  pool: number
  total_count: number
  sent_count: number
  skipped_count: number
  failed_count: number
  last_progress_id?: number
  status: 'idle' | 'running' | 'paused' | 'waiting_for_action' | 'completed' | 'stopped' | 'interrupted' | string
  last_stop_reason?: StopReason
  active: boolean
  runtime?: JobRuntimeSnapshot
  created_at: number
  updated_at: number
}

export interface ParseXmlRequest {
  xml_content: string
  rigor?: boolean
  time_offset_ms?: number | null
  remove_modes?: number[]
  preview_limit?: number
}

export interface ParseXmlPreviewResponse {
  total_count: number
  has_mode7: boolean
  removed_modes: [number, number][]
  rigor_removed_count: number
  preview_items: DanmakuTask[]
}

export interface CreateTaskRequest {
  account_id: string
  video: VideoTarget
  pool: number
  title?: string | null
  xml_content: string
  rigor?: boolean
  time_offset_ms?: number | null
  remove_modes?: number[]
}

export interface CreateTaskResponse {
  task: TaskView
  has_mode7: boolean
  removed_modes: [number, number][]
  rigor_removed_count: number
}

export interface UpdateTaskRequest {
  account_id?: string
  pool?: number
  title?: string
}

export interface TaskItemsPage {
  total: number
  offset: number
  limit: number
  items: DanmakuTask[]
}

export interface StartTaskRequest {
  mode?: InteractionMode
  interval_ms?: number
  send_from?: SendFrom
  retry_interval_ms?: number
  auto_retry?: AutoRetry
  action_timeout_ms?: number
  disable_action_timeout?: boolean
}
