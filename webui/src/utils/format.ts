import type { DanmakuStatus, SendEvent, StopReason } from '../api/types'

export const DANMAKU_MODES: { value: number; label: string }[] = [
  { value: 1, label: '1 · 滚动弹幕' },
  { value: 4, label: '4 · 底部弹幕' },
  { value: 5, label: '5 · 顶部弹幕' },
  { value: 6, label: '6 · 逆向弹幕' },
  { value: 7, label: '7 · 高级弹幕 (m7)' },
  { value: 8, label: '8 · 代码弹幕' },
  { value: 9, label: '9 · BAS 弹幕' },
]

export const POOL_LABELS: Record<number, string> = {
  0: '普通池 (0)',
  1: '字幕池 (1)',
  2: '特殊池 (2)',
}

export function modeLabel(mode: number): string {
  const found = DANMAKU_MODES.find((m) => m.value === mode)
  return found ? found.label : `模式 ${mode}`
}

export function modeShort(mode: number): string {
  switch (mode) {
    case 1:
      return '滚动'
    case 4:
      return '底部'
    case 5:
      return '顶部'
    case 6:
      return '逆向'
    case 7:
      return '高级'
    case 8:
      return '代码'
    case 9:
      return 'BAS'
    default:
      return `M${mode}`
  }
}

export function poolLabel(pool: number): string {
  return POOL_LABELS[pool] ?? `池 ${pool}`
}

export function formatTimestamp(unixSec?: number | null): string {
  if (!unixSec) return '—'
  const d = new Date(unixSec * 1000)
  const pad = (n: number) => String(n).padStart(2, '0')
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`
}

export function formatClock(unixSec: number): string {
  const d = new Date(unixSec * 1000)
  const pad = (n: number) => String(n).padStart(2, '0')
  return `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`
}

export function formatProgressMs(ms: number): string {
  const totalSec = Math.floor(ms / 1000)
  const remainMs = ms % 1000
  const mins = Math.floor(totalSec / 60)
  const secs = totalSec % 60
  const pad2 = (n: number) => String(n).padStart(2, '0')
  const pad3 = (n: number) => String(n).padStart(3, '0')
  return `${pad2(mins)}:${pad2(secs)}.${pad3(remainMs)}`
}

export function colorToHex(color: number): string {
  const clamped = Math.max(0, Math.min(0xffffff, Math.round(color)))
  return `#${clamped.toString(16).padStart(6, '0').toUpperCase()}`
}

export function hexToColor(hex: string): number {
  const cleaned = hex.trim().replace(/^#/, '')
  const parsed = Number.parseInt(cleaned, 16)
  if (Number.isNaN(parsed)) return 0xffffff
  return Math.max(0, Math.min(0xffffff, parsed))
}

export function normalizeItemStatus(status?: DanmakuStatus): DanmakuStatus {
  return status ?? { state: 'pending' }
}

export function taskStatusMeta(status: string): { label: string; tone: string } {
  switch (status) {
    case 'running':
      return { label: '发送中', tone: 'accent' }
    case 'paused':
      return { label: '已暂停', tone: 'warn' }
    case 'waiting_for_action':
      return { label: '等待人工处理', tone: 'danger' }
    case 'completed':
    case 'finished':
      return { label: '已完成', tone: 'ok' }
    case 'stopped':
      return { label: '已停止', tone: 'muted' }
    case 'interrupted':
      return { label: '意外中断', tone: 'warn' }
    default:
      return { label: '待启动', tone: 'muted' }
  }
}

export function formatStopReason(reason?: StopReason | null): string {
  if (!reason) return ''
  switch (reason.reason) {
    case 'completed':
      return '全部弹幕发送完毕'
    case 'no_pending_items':
      return '没有待发送弹幕'
    case 'user_stopped':
      return '用户手动停止（已保存断点）'
    case 'action_timeout':
      return '人工处理挂起超时自动退出（已保存断点）'
    case 'fatal_error':
      return `致命错误 [${reason.code}]: ${reason.message}`
    case 're_auth_required':
      return `凭据失效 [${reason.code}]: ${reason.message}`
    case 'command_channel_closed':
      return '控制通道已关闭'
    default:
      return JSON.stringify(reason)
  }
}

export interface FormattedLogLine {
  level: 'info' | 'ok' | 'warn' | 'danger' | 'accent'
  tag: string
  text: string
}

export function formatSendEvent(ev: SendEvent): FormattedLogLine {
  switch (ev.event) {
    case 'state_changed':
      return {
        level: 'info',
        tag: '状态',
        text: `引擎状态变更为 ${taskStatusMeta(ev.state).label}`,
      }
    case 'started':
      return {
        level: 'accent',
        tag: '启动',
        text: `开始发送共 ${ev.total} 条弹幕（间隔 ${ev.interval_ms}ms，重试间隔 ${ev.retry_interval_ms}ms，自动重试 ${
          ev.auto_retry.kind === 'infinite' ? '无限' : `${ev.auto_retry.attempts} 次`
        }）`,
      }
    case 'item_sending':
      return {
        level: 'info',
        tag: `#${ev.id}`,
        text: `[${ev.index}/${ev.total}] 发送中 (${modeShort(ev.mode)}): ${ev.msg}`,
      }
    case 'item_sent':
      return {
        level: 'ok',
        tag: '成功',
        text: `#${ev.id} 发送成功${ev.receipt.dmid_str ? ` (dmid=${ev.receipt.dmid_str})` : ev.receipt.dmid ? ` (dmid=${ev.receipt.dmid})` : ''}${
          ev.was_retried ? ' [重试后成功]' : ''
        }`,
      }
    case 'item_retrying':
      return {
        level: 'warn',
        tag: '重试',
        text: `#${ev.id} 第 ${ev.attempt}${ev.max_attempts ? `/${ev.max_attempts}` : ''} 次重试，${ev.wait_ms}ms 后重试 — [${ev.code}] ${ev.message}`,
      }
    case 'error_reclassified':
      return {
        level: 'warn',
        tag: '重分类',
        text: `#${ev.id} 错误类型变更为 ${ev.error.kind} [${ev.error.code}]: ${ev.error.message}`,
      }
    case 'item_skipped':
      return {
        level: 'warn',
        tag: '跳过',
        text: `#${ev.id} 已跳过: ${ev.reason}`,
      }
    case 'item_failed':
      return {
        level: 'danger',
        tag: '失败',
        text: `#${ev.id} 发送失败 [${ev.code}]: ${ev.message}`,
      }
    case 'credentials_updated':
      return { level: 'ok', tag: '凭据', text: 'B 站凭据已刷新，继续重试当前弹幕' }
    case 'interval_updated':
      return { level: 'accent', tag: '调速', text: `发送间隔已动态调整为 ${ev.interval_ms}ms` }
    case 'paused':
      return { level: 'warn', tag: '暂停', text: '任务已暂停，等待恢复' }
    case 'resumed':
      return { level: 'accent', tag: '恢复', text: '任务已恢复发送' }
    case 'waiting_for_action':
      return {
        level: 'danger',
        tag: '挂起',
        text: `#${ev.prompt.danmaku_id} 需人工处理 (req#${ev.prompt.request_id}, ${ev.prompt.kind.kind})`,
      }
    case 'interaction_resolved':
      return {
        level: 'ok',
        tag: '已处理',
        text: `已收到 req#${ev.request_id} 回复，继续处理 #${ev.danmaku_id}`,
      }
    case 'action_timed_out':
      return {
        level: 'danger',
        tag: '超时',
        text: `req#${ev.request_id} (#${ev.danmaku_id}) 等待人工回复超时，保存断点退出`,
      }
    case 'warning':
      return { level: 'warn', tag: '警告', text: ev.message }
    case 'finished':
      return {
        level: ev.summary.stop_reason.reason === 'completed' ? 'ok' : 'accent',
        tag: '结束',
        text: `任务结束：成功 ${ev.summary.sent} · 跳过 ${ev.summary.skipped} · 失败 ${ev.summary.failed} — ${formatStopReason(ev.summary.stop_reason)}`,
      }
  }
}
