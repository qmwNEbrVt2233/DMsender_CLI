<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, reactive, ref, watch } from 'vue'
import type { InteractionPrompt, InteractionReply } from '../api/types'
import { colorToHex, DANMAKU_MODES, hexToColor } from '../utils/format'

const props = defineProps<{
  prompt: InteractionPrompt
  submitting: boolean
}>()

const emit = defineEmits<{
  reply: [payload: InteractionReply]
}>()

// Modify 表单
const modifyForm = reactive({
  mode: 1,
  msg: '',
  progress: 0,
  colorHex: '#FFFFFF',
  fontsize: 25,
})

// ReAuth 表单
const reAuthForm = reactive({
  sessdata: '',
  csrf: '',
})

const localError = ref('')
const remainingSec = ref<number | null>(null)
let countdownTimer: number | undefined

function syncFromPrompt(p: InteractionPrompt) {
  localError.value = ''
  if (p.kind.kind === 'modify') {
    modifyForm.mode = p.kind.danmaku.mode
    modifyForm.msg = p.kind.danmaku.msg
    modifyForm.progress = p.kind.danmaku.progress
    modifyForm.colorHex = colorToHex(p.kind.danmaku.color)
    modifyForm.fontsize = p.kind.danmaku.fontsize
  }
  if (p.kind.kind === 're_auth') {
    reAuthForm.sessdata = ''
    reAuthForm.csrf = ''
  }

  if (countdownTimer !== undefined) {
    window.clearInterval(countdownTimer)
    countdownTimer = undefined
  }
  if (p.timeout_ms && p.timeout_ms > 0) {
    const deadline = Date.now() + p.timeout_ms
    const tick = () => {
      remainingSec.value = Math.max(0, Math.ceil((deadline - Date.now()) / 1000))
    }
    tick()
    countdownTimer = window.setInterval(tick, 1000)
  } else {
    remainingSec.value = null
  }
}

watch(
  () => props.prompt.request_id,
  () => syncFromPrompt(props.prompt),
  { immediate: true },
)

onMounted(() => syncFromPrompt(props.prompt))
onBeforeUnmount(() => {
  if (countdownTimer !== undefined) window.clearInterval(countdownTimer)
})

const countdownLabel = computed(() => {
  if (remainingSec.value === null) return null
  const mins = Math.floor(remainingSec.value / 60)
  const secs = remainingSec.value % 60
  return `${mins}:${String(secs).padStart(2, '0')}`
})

const titleText = computed(() => {
  switch (props.prompt.kind.kind) {
    case 'modify':
      return '弹幕内容或参数异常 — 请修改后重试或跳过'
    case 're_auth':
      return 'B 站账号凭据失效 — 请更新 Cookie 后继续'
    case 'retry_exhausted':
      return '自动重试次数已耗尽 — 请决定是否继续重试'
    case 'fatal':
      return '遇到致命错误 — 请决定停止或跳过继续'
  }
})

function submitModify() {
  localError.value = ''
  if (!modifyForm.msg.trim()) {
    localError.value = '弹幕内容不能为空'
    return
  }
  emit('reply', {
    action: 'modify_danmaku',
    patch: {
      mode: Number(modifyForm.mode),
      msg: modifyForm.msg,
      progress: Math.max(0, Math.round(Number(modifyForm.progress) || 0)),
      color: hexToColor(modifyForm.colorHex),
      fontsize: Math.max(1, Math.min(255, Math.round(Number(modifyForm.fontsize) || 25))),
    },
  })
}

function submitReAuth() {
  localError.value = ''
  if (!reAuthForm.sessdata.trim() || !reAuthForm.csrf.trim()) {
    localError.value = '请同时填写新的 SESSDATA 与 bili_jct (csrf)'
    return
  }
  emit('reply', {
    action: 'update_credentials',
    credentials: {
      sessdata: reAuthForm.sessdata.trim(),
      csrf: reAuthForm.csrf.trim(),
    },
  })
}
</script>

<template>
  <section class="action-panel">
    <div class="row-between">
      <div class="row">
        <span class="pill danger"><span class="dot pulse" /> 严格保序挂起中</span>
        <strong>{{ titleText }}</strong>
      </div>
      <div class="row text-xs muted">
        <span class="mono">req#{{ prompt.request_id }}</span>
        <span class="mono">弹幕 #{{ prompt.danmaku_id }}</span>
        <span v-if="countdownLabel" class="pill warn">超时倒计时 {{ countdownLabel }}</span>
      </div>
    </div>

    <div class="err-box mt-12">
      <template v-if="prompt.kind.kind === 'retry_exhausted'">
        已自动重试 <strong>{{ prompt.kind.attempts }}</strong> 次仍失败，最后返回
        <code>{{ prompt.kind.last_code }}</code>：{{ prompt.kind.last_message }}
      </template>
      <template v-else>
        返回错误码 <code>{{ prompt.kind.code }}</code>：{{ prompt.kind.message }}
      </template>
    </div>

    <div v-if="localError" class="alert danger mt-12">{{ localError }}</div>

    <!-- 1. Modify -->
    <div v-if="prompt.kind.kind === 'modify'" class="mt-12 form-stack">
      <div class="field">
        <label>修改弹幕内容</label>
        <textarea v-model="modifyForm.msg" rows="3" />
      </div>
      <div class="grid-4">
        <div class="field">
          <label>模式</label>
          <select v-model.number="modifyForm.mode">
            <option v-for="m in DANMAKU_MODES" :key="m.value" :value="m.value">
              {{ m.label }}
            </option>
          </select>
        </div>
        <div class="field">
          <label>时间（ms）</label>
          <input v-model.number="modifyForm.progress" type="number" min="0" />
        </div>
        <div class="field">
          <label>字号</label>
          <input v-model.number="modifyForm.fontsize" type="number" min="1" max="255" />
        </div>
        <div class="field">
          <label>颜色</label>
          <div class="row">
            <input v-model="modifyForm.colorHex" type="color" class="color-input" />
            <input v-model="modifyForm.colorHex" type="text" class="mono" style="flex: 1" />
          </div>
        </div>
      </div>

      <div class="row mt-8">
        <button class="btn btn-primary" :disabled="submitting" @click="submitModify">
          保存修改并重试
        </button>
        <button class="btn btn-warn" :disabled="submitting" @click="emit('reply', { action: 'skip' })">
          跳过当前弹幕
        </button>
        <button
          class="btn btn-danger"
          :disabled="submitting"
          @click="emit('reply', { action: 'stop' })"
        >
          停止任务（保留断点）
        </button>
      </div>
    </div>

    <!-- 2. ReAuth -->
    <div v-else-if="prompt.kind.kind === 're_auth'" class="mt-12 form-stack">
      <div class="grid-2">
        <div class="field">
          <label>新的 SESSDATA</label>
          <input v-model="reAuthForm.sessdata" type="password" placeholder="粘贴新 SESSDATA（提交后自动加密写回账号）" />
        </div>
        <div class="field">
          <label>新的 bili_jct (csrf)</label>
          <input v-model="reAuthForm.csrf" type="password" placeholder="粘贴新 bili_jct" />
        </div>
      </div>
      <div class="row mt-8">
        <button class="btn btn-primary" :disabled="submitting" @click="submitReAuth">
          更新凭据并重试
        </button>
        <button
          class="btn"
          :disabled="submitting"
          @click="emit('reply', { action: 'reload_credentials_and_retry' })"
        >
          我已在账号页更新，重载并重试
        </button>
        <RouterLink to="/accounts" target="_blank" class="btn btn-sm">
          打开账号管理 ↗
        </RouterLink>
        <button
          class="btn btn-danger"
          :disabled="submitting"
          @click="emit('reply', { action: 'stop' })"
        >
          停止任务（保留断点）
        </button>
      </div>
    </div>

    <!-- 3. RetryExhausted -->
    <div v-else-if="prompt.kind.kind === 'retry_exhausted'" class="row mt-12">
      <button
        class="btn btn-primary"
        :disabled="submitting"
        @click="emit('reply', { action: 'continue_retry' })"
      >
        继续新一轮重试
      </button>
      <button class="btn btn-warn" :disabled="submitting" @click="emit('reply', { action: 'skip' })">
        跳过此条继续
      </button>
      <button
        class="btn btn-danger"
        :disabled="submitting"
        @click="emit('reply', { action: 'stop' })"
      >
        停止任务（保留断点）
      </button>
    </div>

    <!-- 4. Fatal -->
    <div v-else-if="prompt.kind.kind === 'fatal'" class="row mt-12">
      <button
        class="btn btn-danger-solid"
        :disabled="submitting"
        @click="emit('reply', { action: 'stop' })"
      >
        停止任务（保留断点）
      </button>
      <button
        class="btn btn-warn"
        :disabled="submitting"
        @click="emit('reply', { action: 'continue_after_fatal' })"
      >
        标记失败并继续下一条
      </button>
    </div>
  </section>
</template>

<style scoped>
.action-panel {
  border: 2px solid var(--danger);
  background: color-mix(in srgb, var(--danger-bg) 45%, var(--card));
  border-radius: var(--radius);
  padding: 18px 20px;
  margin-top: 16px;
}

.err-box {
  background: var(--card);
  border: 1px solid var(--border);
  border-radius: 8px;
  padding: 10px 12px;
  font-size: 13px;
}

.form-stack {
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.color-input {
  width: 40px;
  height: 36px;
  padding: 2px;
  border-radius: 8px;
  border: 1px solid var(--border);
  background: var(--bg);
  cursor: pointer;
}
</style>
