<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, reactive, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { api, ApiClientError, openTaskEventsSse } from '../api/client'
import type {
  AccountView,
  DanmakuPatch,
  DanmakuTask,
  InteractionMode,
  InteractionReply,
  JobEventEnvelope,
  JobRuntimeSnapshot,
  StartTaskRequest,
  TaskView,
} from '../api/types'
import EditDanmakuModal from '../components/EditDanmakuModal.vue'
import InteractionPanel from '../components/InteractionPanel.vue'
import { useToast } from '../composables/useToast'
import {
  colorToHex,
  formatClock,
  formatProgressMs,
  formatSendEvent,
  formatStopReason,
  formatTimestamp,
  modeShort,
  normalizeItemStatus,
  POOL_LABELS,
  poolLabel,
  taskStatusMeta,
} from '../utils/format'

const route = useRoute()
const router = useRouter()
const { showToast } = useToast()

const taskId = computed(() => String(route.params.id))

const task = ref<TaskView | null>(null)
const accounts = ref<AccountView[]>([])
const loading = ref(true)
const errorText = ref('')

// SSE 实时状态
const runtime = ref<JobRuntimeSnapshot | null>(null)
const active = ref(false)
const sseStatus = ref<'idle' | 'connecting' | 'connected' | 'reconnecting'>('idle')
const events = ref<JobEventEnvelope[]>([])
const autoScroll = ref(true)
const logBoxRef = ref<HTMLElement | null>(null)
let closeSse: (() => void) | null = null

// 启动参数表单
const startForm = reactive({
  mode: 'interactive' as InteractionMode,
  intervalMs: 10000,
  sendFromKind: 'last' as 'last' | 'beginning' | 'id',
  sendFromId: 1,
  retryIntervalMs: 10000,
  autoRetryKind: 'finite' as 'finite' | 'infinite',
  autoRetryAttempts: 5,
  actionTimeoutMin: 15,
  disableActionTimeout: false,
})

const starting = ref(false)
const controlling = ref(false)
const liveIntervalMs = ref<number>(10000)
const submittingAction = ref(false)

// 下半区 Tab：日志 vs 弹幕条目
const activeTab = ref<'logs' | 'items'>('logs')

// 弹幕条目分页
const itemsFilter = ref<'all' | 'pending' | 'sent' | 'skipped' | 'failed'>('all')
const itemsOffset = ref(0)
const itemsLimit = 50
const itemsTotal = ref(0)
const items = ref<DanmakuTask[]>([])
const loadingItems = ref(false)

// 编辑单条弹幕弹窗
const editingItem = ref<DanmakuTask | null>(null)
const savingItem = ref(false)

// 编辑任务配置弹窗
const editTaskOpen = ref(false)
const savingTask = ref(false)
const editTaskForm = reactive({
  title: '',
  account_id: '',
  pool: 1,
})

const boundAccount = computed(() =>
  accounts.value.find((a) => a.id === task.value?.account_id) ?? null,
)

const displayState = computed(() => {
  if (active.value && runtime.value) return runtime.value.state
  return task.value?.status ?? 'idle'
})

const counts = computed(() => {
  const total = task.value?.total_count ?? runtime.value?.total ?? 0
  const sent = active.value && runtime.value ? runtime.value.sent : (task.value?.sent_count ?? 0)
  const skipped =
    active.value && runtime.value ? runtime.value.skipped : (task.value?.skipped_count ?? 0)
  const failed =
    active.value && runtime.value ? runtime.value.failed : (task.value?.failed_count ?? 0)
  const denom = Math.max(total, 1)
  return {
    total,
    sent,
    skipped,
    failed,
    pending: Math.max(0, total - sent - skipped - failed),
    sentPct: (sent / denom) * 100,
    skippedPct: (skipped / denom) * 100,
    failedPct: (failed / denom) * 100,
  }
})

const pendingPrompt = computed(() => (active.value ? runtime.value?.pending_prompt ?? null : null))

function scrollLogsToBottom() {
  if (!autoScroll.value) return
  void nextTick(() => {
    const el = logBoxRef.value
    if (el) el.scrollTop = el.scrollHeight
  })
}

function disconnectSse() {
  if (closeSse) {
    closeSse()
    closeSse = null
  }
  sseStatus.value = 'idle'
}

function applyLiveEvent(env: JobEventEnvelope) {
  if (events.value.some((e) => e.seq === env.seq)) return
  events.value.push(env)
  if (events.value.length > 500) {
    events.value.splice(0, events.value.length - 500)
  }

  const rt = runtime.value
  const ev = env.event
  if (rt) {
    rt.last_seq = Math.max(rt.last_seq, env.seq)
    switch (ev.event) {
      case 'state_changed':
        rt.state = ev.state
        break
      case 'started':
        rt.total = ev.total
        rt.interval_ms = ev.interval_ms
        liveIntervalMs.value = ev.interval_ms
        break
      case 'item_sending':
        rt.current_item_id = ev.id
        break
      case 'item_sent':
        rt.sent += 1
        break
      case 'item_skipped':
        rt.skipped += 1
        break
      case 'item_failed':
        rt.failed += 1
        break
      case 'interval_updated':
        rt.interval_ms = ev.interval_ms
        liveIntervalMs.value = ev.interval_ms
        break
      case 'waiting_for_action':
        rt.pending_prompt = ev.prompt
        break
      case 'interaction_resolved':
      case 'action_timed_out':
        rt.pending_prompt = undefined
        break
      case 'finished':
        rt.pending_prompt = undefined
        rt.sent = ev.summary.sent
        rt.skipped = ev.summary.skipped
        rt.failed = ev.summary.failed
        rt.last_summary = ev.summary
        active.value = false
        disconnectSse()
        void loadTask(true)
        void loadItems()
        break
    }
  }
  scrollLogsToBottom()
}

function connectSse() {
  disconnectSse()
  sseStatus.value = 'connecting'
  closeSse = openTaskEventsSse(taskId.value, {
    onOpen: () => {
      sseStatus.value = 'connected'
    },
    onSnapshot: (snap) => {
      sseStatus.value = 'connected'
      active.value = snap.active
      runtime.value = snap.runtime
      if (snap.runtime.interval_ms > 0) {
        liveIntervalMs.value = snap.runtime.interval_ms
      }
      if (snap.recent_events.length > 0) {
        events.value = snap.recent_events
        scrollLogsToBottom()
      }
      if (!snap.active) {
        // 非活跃任务发完首帧快照后立即关闭连接，避免浏览器自动重连循环
        disconnectSse()
      }
    },
    onEvent: (env) => {
      applyLiveEvent(env)
    },
    onError: () => {
      if (active.value) {
        sseStatus.value = 'reconnecting'
      } else {
        disconnectSse()
      }
    },
  })
}

async function loadTask(silent = false) {
  if (!silent) loading.value = true
  errorText.value = ''
  try {
    const [t, accs] = await Promise.all([api.getTask(taskId.value), api.listAccounts()])
    task.value = t
    accounts.value = accs
    active.value = t.active
    runtime.value = t.runtime ?? null
    if (t.runtime?.interval_ms) {
      liveIntervalMs.value = t.runtime.interval_ms
    }
    if (t.active && !closeSse) {
      connectSse()
    }
  } catch (err) {
    errorText.value = err instanceof ApiClientError ? err.message : '加载任务详情失败'
  } finally {
    loading.value = false
  }
}

async function loadItems() {
  loadingItems.value = true
  try {
    const page = await api.listTaskItems(
      taskId.value,
      itemsFilter.value,
      itemsOffset.value,
      itemsLimit,
    )
    items.value = page.items
    itemsTotal.value = page.total
  } catch (err) {
    showToast(err instanceof ApiClientError ? err.message : '加载弹幕列表失败', 'error')
  } finally {
    loadingItems.value = false
  }
}

async function startTask() {
  starting.value = true
  try {
    const payload: StartTaskRequest = {
      mode: startForm.mode,
      interval_ms: Math.max(0, Math.round(Number(startForm.intervalMs) || 0)),
      retry_interval_ms: Math.max(0, Math.round(Number(startForm.retryIntervalMs) || 0)),
      send_from:
        startForm.sendFromKind === 'id'
          ? { kind: 'id', id: Math.max(1, Math.round(Number(startForm.sendFromId) || 1)) }
          : { kind: startForm.sendFromKind },
      auto_retry:
        startForm.autoRetryKind === 'infinite'
          ? { kind: 'infinite' }
          : { kind: 'finite', attempts: Math.max(1, Math.round(Number(startForm.autoRetryAttempts) || 5)) },
      disable_action_timeout: startForm.disableActionTimeout,
      action_timeout_ms: startForm.disableActionTimeout
        ? undefined
        : Math.max(1, Math.round(Number(startForm.actionTimeoutMin) || 15)) * 60 * 1000,
    }
    const snap = await api.startTask(taskId.value, payload)
    active.value = true
    runtime.value = snap
    liveIntervalMs.value = snap.interval_ms
    events.value = []
    activeTab.value = 'logs'
    connectSse()
    showToast('发送任务已启动', 'success')
  } catch (err) {
    showToast(err instanceof ApiClientError ? err.message : '启动任务失败', 'error', 4500)
  } finally {
    starting.value = false
  }
}

async function runControl(action: 'pause' | 'resume' | 'stop') {
  controlling.value = true
  try {
    if (action === 'pause') {
      await api.pauseTask(taskId.value)
      showToast('已发送暂停指令', 'info')
    } else if (action === 'resume') {
      await api.resumeTask(taskId.value)
      showToast('已发送恢复指令', 'success')
    } else {
      await api.stopTask(taskId.value)
      showToast('已发送优雅停止指令，将保存当前断点', 'warn')
    }
  } catch (err) {
    showToast(err instanceof ApiClientError ? err.message : '操作失败', 'error')
  } finally {
    controlling.value = false
  }
}

async function applyLiveInterval() {
  const val = Math.max(0, Math.round(Number(liveIntervalMs.value) || 0))
  try {
    await api.updateTaskInterval(taskId.value, val)
    showToast(`发送间隔已调整为 ${val} ms`, 'success')
  } catch (err) {
    showToast(err instanceof ApiClientError ? err.message : '更新间隔失败', 'error')
  }
}

async function handleInteractionReply(reply: InteractionReply) {
  const prompt = pendingPrompt.value
  if (!prompt) return
  submittingAction.value = true
  try {
    await api.submitTaskAction(taskId.value, prompt.request_id, reply)
    showToast('已提交处理指令', 'success')
  } catch (err) {
    showToast(err instanceof ApiClientError ? err.message : '提交交互指令失败', 'error', 4000)
  } finally {
    submittingAction.value = false
  }
}

function openEditTask() {
  if (!task.value) return
  editTaskForm.title = task.value.title
  editTaskForm.account_id = task.value.account_id
  editTaskForm.pool = task.value.pool
  editTaskOpen.value = true
}

async function saveTaskConfig() {
  savingTask.value = true
  try {
    task.value = await api.updateTask(taskId.value, {
      title: editTaskForm.title.trim(),
      account_id: editTaskForm.account_id,
      pool: editTaskForm.pool,
    })
    editTaskOpen.value = false
    showToast('任务配置已更新', 'success')
  } catch (err) {
    showToast(err instanceof ApiClientError ? err.message : '更新任务失败', 'error')
  } finally {
    savingTask.value = false
  }
}

async function saveDanmakuEdit(patch: DanmakuPatch) {
  if (!editingItem.value) return
  savingItem.value = true
  try {
    const updated = await api.updateTaskItem(taskId.value, editingItem.value.id, patch)
    const idx = items.value.findIndex((i) => i.id === updated.id)
    if (idx !== -1) items.value[idx] = updated
    editingItem.value = null
    showToast(`弹幕 #${updated.id} 已保存`, 'success')
  } catch (err) {
    showToast(err instanceof ApiClientError ? err.message : '保存弹幕失败', 'error')
  } finally {
    savingItem.value = false
  }
}

async function deleteCurrentTask() {
  if (!task.value) return
  if (!window.confirm(`确定删除任务「${task.value.title}」吗？`)) return
  try {
    await api.deleteTask(task.value.id)
    showToast('任务已删除', 'success')
    await router.replace('/tasks')
  } catch (err) {
    showToast(err instanceof ApiClientError ? err.message : '删除失败', 'error')
  }
}

function changeItemsFilter(next: 'all' | 'pending' | 'sent' | 'skipped' | 'failed') {
  itemsFilter.value = next
  itemsOffset.value = 0
  void loadItems()
}

function changePage(delta: number) {
  const next = itemsOffset.value + delta * itemsLimit
  if (next < 0 || next >= itemsTotal.value) return
  itemsOffset.value = next
  void loadItems()
}

function itemDmid(dm: DanmakuTask): string {
  const st = normalizeItemStatus(dm.status)
  if (st.state !== 'sent') return '—'
  return st.dmid_str ?? (st.dmid !== undefined ? String(st.dmid) : '—')
}

function itemSkipReason(dm: DanmakuTask): string {
  const st = normalizeItemStatus(dm.status)
  return st.state === 'skipped' ? st.reason : ''
}

function itemFailDetail(dm: DanmakuTask): string {
  const st = normalizeItemStatus(dm.status)
  return st.state === 'failed' ? `[${st.code}] ${st.message}` : ''
}

watch(taskId, async () => {
  disconnectSse()
  events.value = []
  itemsOffset.value = 0
  await loadTask()
  await loadItems()
})

onMounted(async () => {
  await loadTask()
  await loadItems()
})

onBeforeUnmount(() => {
  disconnectSse()
})
</script>

<template>
  <div v-if="loading && !task" class="card empty-box">正在加载任务控制台...</div>

  <div v-else-if="errorText && !task" class="card">
    <div class="alert danger">{{ errorText }}</div>
    <RouterLink to="/tasks" class="btn mt-12">← 返回任务列表</RouterLink>
  </div>

  <template v-else-if="task">
    <!-- 顶部信息栏 -->
    <div class="page-head">
      <div>
        <div class="row">
          <RouterLink to="/tasks" class="btn btn-sm">← 任务列表</RouterLink>
          <span class="pill" :class="taskStatusMeta(displayState).tone">
            <span class="dot" :class="{ pulse: active }" />
            {{ taskStatusMeta(displayState).label }}
          </span>
          <span v-if="sseStatus === 'connected'" class="pill ok">SSE 已连接</span>
          <span v-else-if="sseStatus === 'reconnecting'" class="pill warn">SSE 重连中...</span>
        </div>
        <h1 class="mt-8">{{ task.title }}</h1>
        <p class="row text-xs muted">
          <span v-if="task.bvid" class="mono">{{ task.bvid }}</span>
          <span class="mono">CID {{ task.cid }}</span>
          <span>{{ poolLabel(task.pool) }}</span>
          <span>
            账号：{{ boundAccount?.label ?? task.account_id }}
            <template v-if="boundAccount?.bili_uname">({{ boundAccount.bili_uname }})</template>
          </span>
          <span>更新于 {{ formatTimestamp(task.updated_at) }}</span>
        </p>
      </div>

      <div class="row">
        <button class="btn btn-sm" @click="loadTask(true); loadItems()">刷新</button>
        <button class="btn btn-sm" :disabled="active" @click="openEditTask">修改配置</button>
        <button class="btn btn-sm btn-danger" :disabled="active" @click="deleteCurrentTask">
          删除任务
        </button>
      </div>
    </div>

    <!-- 进度总览卡片 -->
    <section class="card">
      <div class="progress-track">
        <div class="progress-seg sent" :style="{ width: `${counts.sentPct}%` }" />
        <div class="progress-seg skipped" :style="{ width: `${counts.skippedPct}%` }" />
        <div class="progress-seg failed" :style="{ width: `${counts.failedPct}%` }" />
      </div>

      <div class="grid-4 mt-12">
        <div class="metric-box">
          <span class="text-xs muted">已发送 / 总计</span>
          <strong class="metric-val ok-text">{{ counts.sent }} / {{ counts.total }}</strong>
        </div>
        <div class="metric-box">
          <span class="text-xs muted">待发送</span>
          <strong class="metric-val">{{ counts.pending }}</strong>
        </div>
        <div class="metric-box">
          <span class="text-xs muted">已跳过 / 失败</span>
          <strong class="metric-val">
            <span class="warn-text">{{ counts.skipped }}</span> /
            <span class="danger-text">{{ counts.failed }}</span>
          </strong>
        </div>
        <div class="metric-box">
          <span class="text-xs muted">{{ active ? '当前处理条目' : '断点位置' }}</span>
          <strong class="metric-val mono">
            {{
              active
                ? runtime?.current_item_id
                  ? `#${runtime.current_item_id}`
                  : '准备中'
                : task.last_progress_id
                  ? `#${task.last_progress_id}`
                  : '尚未开始'
            }}
          </strong>
        </div>
      </div>

      <div v-if="task.last_stop_reason && !active" class="alert info mt-12 text-sm">
        上次结束原因：<strong>{{ formatStopReason(task.last_stop_reason) }}</strong>
      </div>

      <!-- 运行中控制条 -->
      <div v-if="active" class="control-bar mt-16">
        <div class="row">
          <button
            v-if="displayState === 'paused'"
            class="btn btn-ok"
            :disabled="controlling"
            @click="runControl('resume')"
          >
            继续发送
          </button>
          <button
            v-else
            class="btn btn-warn"
            :disabled="controlling || displayState === 'waiting_for_action'"
            @click="runControl('pause')"
          >
            暂停发送
          </button>
          <button class="btn btn-danger-solid" :disabled="controlling" @click="runControl('stop')">
            优雅停止（保留断点）
          </button>
        </div>

        <div class="row">
          <span class="text-xs muted">动态间隔 (ms)：</span>
          <input
            v-model.number="liveIntervalMs"
            type="number"
            min="0"
            step="500"
            style="width: 110px"
          />
          <button class="btn btn-sm" @click="applyLiveInterval">应用</button>
        </div>
      </div>

      <!-- 未运行时：启动配置面板 -->
      <div v-else class="start-panel mt-16">
        <div class="grid-4">
          <div class="field">
            <label>异常交互模式</label>
            <select v-model="startForm.mode">
              <option value="interactive">交互挂起（推荐，保序等待网页处理）</option>
              <option value="auto">全自动（异常跳过/凭据失效退出）</option>
            </select>
          </div>

          <div class="field">
            <label>发送间隔（毫秒）</label>
            <input v-model.number="startForm.intervalMs" type="number" min="0" step="500" />
          </div>

          <div class="field">
            <label>起始位置</label>
            <select v-model="startForm.sendFromKind">
              <option value="last">从上次断点续传</option>
              <option value="beginning">重置进度从头发送</option>
              <option value="id">从指定弹幕 ID 开始</option>
            </select>
          </div>

          <div v-if="startForm.sendFromKind === 'id'" class="field">
            <label>起始弹幕 ID</label>
            <input v-model.number="startForm.sendFromId" type="number" min="1" />
          </div>
          <div v-else class="field">
            <label>重试间隔（毫秒）</label>
            <input v-model.number="startForm.retryIntervalMs" type="number" min="0" step="500" />
          </div>
        </div>

        <div class="grid-3 mt-12">
          <div class="field">
            <label>自动重试策略</label>
            <div class="row">
              <select v-model="startForm.autoRetryKind" style="flex: 1">
                <option value="finite">有限次数</option>
                <option value="infinite">无限重试</option>
              </select>
              <input
                v-if="startForm.autoRetryKind === 'finite'"
                v-model.number="startForm.autoRetryAttempts"
                type="number"
                min="1"
                style="width: 82px"
              />
            </div>
          </div>

          <div class="field">
            <label>挂起等待超时（分钟）</label>
            <input
              v-model.number="startForm.actionTimeoutMin"
              type="number"
              min="1"
              :disabled="startForm.disableActionTimeout"
            />
          </div>

          <div class="field" style="justify-content: flex-end">
            <label class="check-row" style="height: 38px">
              <input v-model="startForm.disableActionTimeout" type="checkbox" />
              <span>禁用挂起超时（无限等待人工回复）</span>
            </label>
          </div>
        </div>

        <div class="row mt-16">
          <button class="btn btn-primary" :disabled="starting" @click="startTask">
            {{
              starting
                ? '启动中...'
                : task.last_progress_id && startForm.sendFromKind === 'last'
                  ? `从断点 #${task.last_progress_id} 之后续传`
                  : '启动发送任务'
            }}
          </button>
        </div>
      </div>
    </section>

    <!-- 实时挂起人工交互弹窗卡片 -->
    <InteractionPanel
      v-if="pendingPrompt"
      :prompt="pendingPrompt"
      :submitting="submittingAction"
      @reply="handleInteractionReply"
    />

    <!-- 下半区：SSE 日志 / 弹幕条目列表 -->
    <section class="card mt-16">
      <div class="row-between mb-12">
        <div class="row">
          <button
            class="btn btn-sm"
            :class="{ 'btn-primary': activeTab === 'logs' }"
            @click="activeTab = 'logs'"
          >
            实时事件流 ({{ events.length }})
          </button>
          <button
            class="btn btn-sm"
            :class="{ 'btn-primary': activeTab === 'items' }"
            @click="activeTab = 'items'; loadItems()"
          >
            弹幕列表 ({{ task.total_count }})
          </button>
        </div>

        <div v-if="activeTab === 'logs'" class="row">
          <label class="check-row text-xs muted">
            <input v-model="autoScroll" type="checkbox" />
            <span>自动滚动到底部</span>
          </label>
          <button class="btn btn-sm" @click="events = []">清空视图</button>
        </div>

        <div v-else class="row">
          <button
            v-for="st in (['all', 'pending', 'sent', 'skipped', 'failed'] as const)"
            :key="st"
            class="btn btn-sm"
            :class="{ 'btn-primary': itemsFilter === st }"
            @click="changeItemsFilter(st)"
          >
            {{
              st === 'all'
                ? '全部'
                : st === 'pending'
                  ? '待发'
                  : st === 'sent'
                    ? '已发'
                    : st === 'skipped'
                      ? '跳过'
                      : '失败'
            }}
          </button>
        </div>
      </div>

      <!-- 实时事件日志面板 -->
      <div v-if="activeTab === 'logs'" ref="logBoxRef" class="log-box">
        <div v-if="events.length === 0" class="muted text-sm" style="padding: 18px; text-align: center">
          {{ active ? '已连接实时流，等待事件推送...' : '暂无运行日志；启动任务后将在此实时推送每条弹幕的发送与重试状态。' }}
        </div>
        <div v-for="env in events" :key="env.seq" class="log-line">
          <span class="log-time mono">{{ formatClock(env.timestamp) }}</span>
          <span class="log-seq mono">#{{ env.seq }}</span>
          <span class="log-tag" :class="formatSendEvent(env.event).level">
            {{ formatSendEvent(env.event).tag }}
          </span>
          <span class="log-msg">{{ formatSendEvent(env.event).text }}</span>
        </div>
      </div>

      <!-- 弹幕条目表格 -->
      <div v-else>
        <div v-if="loadingItems && items.length === 0" class="empty-box">正在加载弹幕条目...</div>
        <div v-else-if="items.length === 0" class="empty-box">当前筛选条件下没有弹幕条目。</div>
        <div v-else class="table-wrap">
          <table>
            <thead>
              <tr>
                <th>#ID</th>
                <th>时间轴</th>
                <th>模式</th>
                <th>颜色 / 字号</th>
                <th>弹幕内容</th>
                <th>状态 / 回执</th>
                <th>操作</th>
              </tr>
            </thead>
            <tbody>
              <tr v-for="dm in items" :key="dm.id">
                <td class="mono muted">{{ dm.id }}</td>
                <td class="mono">{{ formatProgressMs(dm.progress) }}</td>
                <td>{{ modeShort(dm.mode) }} ({{ dm.mode }})</td>
                <td class="mono text-xs">
                  <span class="color-swatch" :style="{ background: colorToHex(dm.color) }" />
                  {{ colorToHex(dm.color) }} / {{ dm.fontsize }}
                </td>
                <td class="msg-cell">{{ dm.msg }}</td>
                <td class="text-xs">
                  <template v-if="normalizeItemStatus(dm.status).state === 'sent'">
                    <span class="pill ok">已发送</span>
                    <div class="mono muted mt-4">dmid: {{ itemDmid(dm) }}</div>
                  </template>
                  <template v-else-if="normalizeItemStatus(dm.status).state === 'skipped'">
                    <span class="pill warn">已跳过</span>
                    <div class="muted mt-4">{{ itemSkipReason(dm) }}</div>
                  </template>
                  <template v-else-if="normalizeItemStatus(dm.status).state === 'failed'">
                    <span class="pill danger">失败</span>
                    <div class="muted mt-4">{{ itemFailDetail(dm) }}</div>
                  </template>
                  <span v-else class="pill">待发送</span>
                </td>
                <td>
                  <button
                    class="btn btn-sm"
                    :disabled="active"
                    :title="active ? '任务运行中不能离线编辑' : '编辑弹幕参数'"
                    @click="editingItem = dm"
                  >
                    编辑
                  </button>
                </td>
              </tr>
            </tbody>
          </table>
        </div>

        <!-- 分页 -->
        <div v-if="itemsTotal > 0" class="row-between mt-12 text-xs muted">
          <span>
            显示第 {{ itemsOffset + 1 }}–{{ Math.min(itemsOffset + items.length, itemsTotal) }} 条，共
            {{ itemsTotal }} 条
          </span>
          <div class="row">
            <button
              class="btn btn-sm"
              :disabled="itemsOffset === 0 || loadingItems"
              @click="changePage(-1)"
            >
              上一页
            </button>
            <button
              class="btn btn-sm"
              :disabled="itemsOffset + itemsLimit >= itemsTotal || loadingItems"
              @click="changePage(1)"
            >
              下一页
            </button>
          </div>
        </div>
      </div>
    </section>

    <!-- 编辑任务配置弹窗 -->
    <div v-if="editTaskOpen" class="modal-backdrop" @click.self="editTaskOpen = false">
      <div class="modal-box">
        <div class="card-title">
          <span>修改任务配置</span>
          <button class="btn btn-sm" @click="editTaskOpen = false">关闭</button>
        </div>

        <form class="form-stack" @submit.prevent="saveTaskConfig">
          <div class="field">
            <label>任务标题</label>
            <input v-model="editTaskForm.title" type="text" required />
          </div>
          <div class="field">
            <label>关联 B 站账号</label>
            <select v-model="editTaskForm.account_id">
              <option v-for="acc in accounts" :key="acc.id" :value="acc.id">
                {{ acc.label }}{{ acc.bili_uname ? ` (${acc.bili_uname})` : '' }}
              </option>
            </select>
          </div>
          <div class="field">
            <label>目标弹幕池</label>
            <select v-model.number="editTaskForm.pool">
              <option v-for="(label, val) in POOL_LABELS" :key="val" :value="Number(val)">
                {{ label }}
              </option>
            </select>
          </div>
          <div class="row mt-8" style="justify-content: flex-end">
            <button type="button" class="btn" @click="editTaskOpen = false">取消</button>
            <button type="submit" class="btn btn-primary" :disabled="savingTask">
              {{ savingTask ? '保存中...' : '保存配置' }}
            </button>
          </div>
        </form>
      </div>
    </div>

    <!-- 离线编辑单条弹幕弹窗 -->
    <EditDanmakuModal
      v-if="editingItem"
      :item="editingItem"
      :saving="savingItem"
      @close="editingItem = null"
      @save="saveDanmakuEdit"
    />
  </template>
</template>

<style scoped>
.metric-box {
  background: var(--card-sub);
  border: 1px solid var(--border);
  border-radius: 10px;
  padding: 10px 12px;
  display: flex;
  flex-direction: column;
  gap: 3px;
}

.metric-val {
  font-size: 18px;
}

.ok-text {
  color: var(--ok);
}

.warn-text {
  color: var(--warn);
}

.danger-text {
  color: var(--danger);
}

.control-bar {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding-top: 14px;
  border-top: 1px solid var(--border);
}

.start-panel {
  padding-top: 14px;
  border-top: 1px solid var(--border);
}

.check-row {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: 13px;
  cursor: pointer;
}

.log-box {
  background: var(--bg);
  border: 1px solid var(--border);
  border-radius: 10px;
  padding: 10px 12px;
  height: 380px;
  overflow-y: auto;
  font-size: 12.5px;
  line-height: 1.7;
}

.log-line {
  display: flex;
  align-items: baseline;
  gap: 8px;
  padding: 2px 0;
  border-bottom: 1px dashed color-mix(in srgb, var(--border) 45%, transparent);
}

.log-line:last-child {
  border-bottom: none;
}

.log-time,
.log-seq {
  color: var(--muted);
  font-size: 11.5px;
  flex-shrink: 0;
}

.log-tag {
  font-size: 11px;
  font-weight: 700;
  padding: 1px 6px;
  border-radius: 5px;
  flex-shrink: 0;
  background: var(--card-sub);
  color: var(--muted);
}

.log-tag.ok {
  background: var(--ok-bg);
  color: var(--ok);
}

.log-tag.warn {
  background: var(--warn-bg);
  color: var(--warn);
}

.log-tag.danger {
  background: var(--danger-bg);
  color: var(--danger);
}

.log-tag.accent {
  background: var(--accent-soft);
  color: var(--accent);
}

.log-msg {
  word-break: break-all;
}

.msg-cell {
  max-width: 360px;
  word-break: break-all;
}

.mt-4 {
  margin-top: 4px;
}

.form-stack {
  display: flex;
  flex-direction: column;
  gap: 12px;
}
</style>
