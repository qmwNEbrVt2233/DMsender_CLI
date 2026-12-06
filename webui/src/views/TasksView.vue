<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import { api, ApiClientError } from '../api/client'
import type { AccountView, TaskView } from '../api/types'
import { useToast } from '../composables/useToast'
import {
  formatStopReason,
  formatTimestamp,
  poolLabel,
  taskStatusMeta,
} from '../utils/format'

const { showToast } = useToast()

const tasks = ref<TaskView[]>([])
const accounts = ref<AccountView[]>([])
const loading = ref(true)
const filter = ref<'all' | 'active' | 'action' | 'pending' | 'completed'>('all')
const keyword = ref('')
const deletingId = ref<string | null>(null)
let pollTimer: number | undefined

const accountMap = computed(() => {
  const map = new Map<string, AccountView>()
  for (const a of accounts.value) map.set(a.id, a)
  return map
})

const stats = computed(() => {
  let active = 0
  let action = 0
  let completed = 0
  for (const t of tasks.value) {
    if (t.active) active++
    if (t.runtime?.pending_prompt || t.status === 'waiting_for_action') action++
    if (t.status === 'completed') completed++
  }
  return { total: tasks.value.length, active, action, completed }
})

const filteredTasks = computed(() => {
  const kw = keyword.value.trim().toLowerCase()
  return tasks.value.filter((t) => {
    if (filter.value === 'active' && !t.active) return false
    if (
      filter.value === 'action' &&
      !(t.runtime?.pending_prompt || t.status === 'waiting_for_action')
    ) {
      return false
    }
    if (filter.value === 'pending' && (t.active || t.status === 'completed')) return false
    if (filter.value === 'completed' && t.status !== 'completed') return false
    if (!kw) return true
    const accName = accountMap.value.get(t.account_id)?.label.toLowerCase() ?? ''
    return (
      t.title.toLowerCase().includes(kw) ||
      t.bvid.toLowerCase().includes(kw) ||
      String(t.cid).includes(kw) ||
      accName.includes(kw)
    )
  })
})

function effectiveCounts(t: TaskView) {
  const sent = t.runtime ? t.runtime.sent : t.sent_count
  const skipped = t.runtime ? t.runtime.skipped : t.skipped_count
  const failed = t.runtime ? t.runtime.failed : t.failed_count
  const total = Math.max(t.total_count, 1)
  return {
    sent,
    skipped,
    failed,
    sentPct: (sent / total) * 100,
    skippedPct: (skipped / total) * 100,
    failedPct: (failed / total) * 100,
  }
}

async function loadAll(silent = false) {
  if (!silent) loading.value = true
  try {
    const [taskList, accList] = await Promise.all([api.listTasks(), api.listAccounts()])
    tasks.value = taskList
    accounts.value = accList
  } catch (err) {
    if (!silent) {
      showToast(err instanceof ApiClientError ? err.message : '加载任务列表失败', 'error')
    }
  } finally {
    loading.value = false
  }
}

async function removeTask(t: TaskView) {
  if (!window.confirm(`确定删除任务「${t.title}」吗？该操作不可恢复。`)) return
  deletingId.value = t.id
  try {
    await api.deleteTask(t.id)
    showToast('任务已删除', 'success')
    await loadAll(true)
  } catch (err) {
    showToast(err instanceof ApiClientError ? err.message : '删除失败', 'error')
  } finally {
    deletingId.value = null
  }
}

onMounted(async () => {
  await loadAll()
  pollTimer = window.setInterval(() => {
    if (tasks.value.some((t) => t.active)) {
      void loadAll(true)
    }
  }, 5000)
})

onBeforeUnmount(() => {
  if (pollTimer !== undefined) window.clearInterval(pollTimer)
})
</script>

<template>
  <div class="page-head">
    <div>
      <h1>任务中心</h1>
      <p>查看所有弹幕发送任务进度、断点状态与待人工处理提醒。</p>
    </div>
    <div class="row">
      <button class="btn" :disabled="loading" @click="loadAll()">刷新</button>
      <RouterLink to="/tasks/new" class="btn btn-primary">+ 新建任务</RouterLink>
    </div>
  </div>

  <!-- 概览数字 -->
  <div class="grid-4 mb-12">
    <div class="card stat-card">
      <span class="text-xs muted">全部任务</span>
      <strong class="stat-num">{{ stats.total }}</strong>
    </div>
    <div class="card stat-card">
      <span class="text-xs muted">运行中</span>
      <strong class="stat-num accent-text">{{ stats.active }}</strong>
    </div>
    <div class="card stat-card">
      <span class="text-xs muted">等待人工处理</span>
      <strong class="stat-num" :class="{ 'danger-text': stats.action > 0 }">
        {{ stats.action }}
      </strong>
    </div>
    <div class="card stat-card">
      <span class="text-xs muted">已完成</span>
      <strong class="stat-num ok-text">{{ stats.completed }}</strong>
    </div>
  </div>

  <!-- 筛选与搜索 -->
  <div class="row-between mb-12">
    <div class="row">
      <button
        class="btn btn-sm"
        :class="{ 'btn-primary': filter === 'all' }"
        @click="filter = 'all'"
      >
        全部
      </button>
      <button
        class="btn btn-sm"
        :class="{ 'btn-primary': filter === 'active' }"
        @click="filter = 'active'"
      >
        运行中 ({{ stats.active }})
      </button>
      <button
        class="btn btn-sm"
        :class="{ 'btn-primary': filter === 'action' }"
        @click="filter = 'action'"
      >
        待人工处理 ({{ stats.action }})
      </button>
      <button
        class="btn btn-sm"
        :class="{ 'btn-primary': filter === 'pending' }"
        @click="filter = 'pending'"
      >
        未完成
      </button>
      <button
        class="btn btn-sm"
        :class="{ 'btn-primary': filter === 'completed' }"
        @click="filter = 'completed'"
      >
        已完成
      </button>
    </div>

    <div style="min-width: 240px; flex: 0 1 300px">
      <input v-model="keyword" type="search" placeholder="搜索标题 / BV / CID / 账号..." />
    </div>
  </div>

  <div v-if="loading && tasks.length === 0" class="card empty-box">正在加载任务...</div>

  <div v-else-if="tasks.length === 0" class="card empty-box">
    <p>还没有任何任务。</p>
    <div class="row mt-12" style="justify-content: center">
      <RouterLink to="/accounts" class="btn">先绑定 B 站账号</RouterLink>
      <RouterLink to="/tasks/new" class="btn btn-primary">创建第一个发送任务</RouterLink>
    </div>
  </div>

  <div v-else-if="filteredTasks.length === 0" class="card empty-box">
    当前筛选条件下没有匹配的任务。
  </div>

  <div v-else class="task-list">
    <div v-for="t in filteredTasks" :key="t.id" class="card task-card">
      <div class="row-between">
        <div class="task-title-wrap">
          <RouterLink :to="`/tasks/${t.id}`" class="task-title">{{ t.title }}</RouterLink>
          <div class="row text-xs muted mt-4">
            <span v-if="t.bvid" class="mono">{{ t.bvid }}</span>
            <span class="mono">CID {{ t.cid }}</span>
            <span>{{ poolLabel(t.pool) }}</span>
            <span>
              账号：{{ accountMap.get(t.account_id)?.label ?? '已关联账号' }}
              <template v-if="accountMap.get(t.account_id)?.bili_uname">
                ({{ accountMap.get(t.account_id)?.bili_uname }})
              </template>
            </span>
            <span>创建于 {{ formatTimestamp(t.created_at) }}</span>
          </div>
        </div>

        <div class="row">
          <span
            class="pill"
            :class="taskStatusMeta(t.runtime ? t.runtime.state : t.status).tone"
          >
            <span class="dot" :class="{ pulse: t.active }" />
            {{ taskStatusMeta(t.runtime ? t.runtime.state : t.status).label }}
          </span>
          <RouterLink :to="`/tasks/${t.id}`" class="btn btn-sm btn-primary">
            打开控制台 →
          </RouterLink>
          <button
            class="btn btn-sm btn-danger"
            :disabled="t.active || deletingId === t.id"
            :title="t.active ? '运行中任务不可删除' : '删除任务'"
            @click="removeTask(t)"
          >
            删除
          </button>
        </div>
      </div>

      <div v-if="t.runtime?.pending_prompt" class="alert danger mt-12 row-between">
        <span>
          <strong>需要人工决策：</strong>弹幕 #{{ t.runtime.pending_prompt.danmaku_id }} 挂起等待处理（{{
            t.runtime.pending_prompt.kind.kind
          }}）
        </span>
        <RouterLink :to="`/tasks/${t.id}`" class="btn btn-sm btn-danger-solid">
          立即处理
        </RouterLink>
      </div>

      <div class="mt-12">
        <div class="progress-track">
          <div class="progress-seg sent" :style="{ width: `${effectiveCounts(t).sentPct}%` }" />
          <div
            class="progress-seg skipped"
            :style="{ width: `${effectiveCounts(t).skippedPct}%` }"
          />
          <div
            class="progress-seg failed"
            :style="{ width: `${effectiveCounts(t).failedPct}%` }"
          />
        </div>
        <div class="row-between text-xs muted mt-8">
          <div class="row">
            <span>总计 <strong>{{ t.total_count }}</strong></span>
            <span class="ok-text">已发 <strong>{{ effectiveCounts(t).sent }}</strong></span>
            <span v-if="effectiveCounts(t).skipped > 0" class="warn-text">
              跳过 <strong>{{ effectiveCounts(t).skipped }}</strong>
            </span>
            <span v-if="effectiveCounts(t).failed > 0" class="danger-text">
              失败 <strong>{{ effectiveCounts(t).failed }}</strong>
            </span>
            <span v-if="t.last_progress_id">断点 #{{ t.last_progress_id }}</span>
          </div>
          <span v-if="t.last_stop_reason && !t.active">
            {{ formatStopReason(t.last_stop_reason) }}
          </span>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.stat-card {
  padding: 14px 16px;
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.stat-card + .stat-card {
  margin-top: 0;
}

.stat-num {
  font-size: 24px;
  line-height: 1.2;
}

.accent-text {
  color: var(--accent);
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

.task-list {
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.task-card + .task-card {
  margin-top: 0;
}

.task-title-wrap {
  min-width: 0;
  flex: 1;
}

.task-title {
  font-size: 16px;
  font-weight: 700;
  text-decoration: none;
}

.task-title:hover {
  color: var(--accent);
}

.mt-4 {
  margin-top: 4px;
}
</style>
