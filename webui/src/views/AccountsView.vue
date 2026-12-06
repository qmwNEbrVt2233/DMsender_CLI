<script setup lang="ts">
import { onMounted, reactive, ref } from 'vue'
import { api, ApiClientError } from '../api/client'
import type { AccountView } from '../api/types'
import { useToast } from '../composables/useToast'
import { formatTimestamp } from '../utils/format'

const { showToast } = useToast()

const accounts = ref<AccountView[]>([])
const loading = ref(true)
const verifyingId = ref<string | null>(null)
const deletingId = ref<string | null>(null)
const showGuide = ref(false)

// 新增/编辑弹窗
const modalOpen = ref(false)
const editingAccount = ref<AccountView | null>(null)
const saving = ref(false)
const modalError = ref('')

const form = reactive({
  label: '',
  sessdata: '',
  csrf: '',
  verify: true,
})

async function loadAccounts() {
  loading.value = true
  try {
    accounts.value = await api.listAccounts()
  } catch (err) {
    showToast(err instanceof ApiClientError ? err.message : '加载账号列表失败', 'error')
  } finally {
    loading.value = false
  }
}

function openCreate() {
  editingAccount.value = null
  form.label = ''
  form.sessdata = ''
  form.csrf = ''
  form.verify = true
  modalError.value = ''
  modalOpen.value = true
}

function openEdit(acc: AccountView) {
  editingAccount.value = acc
  form.label = acc.label
  form.sessdata = ''
  form.csrf = ''
  form.verify = false
  modalError.value = ''
  modalOpen.value = true
}

async function submitModal() {
  modalError.value = ''
  if (!form.label.trim()) {
    modalError.value = '请填写账号备注名称'
    return
  }

  saving.value = true
  try {
    if (editingAccount.value) {
      const payload: { label?: string; sessdata?: string; csrf?: string; verify?: boolean } = {
        label: form.label.trim(),
        verify: form.verify,
      }
      if (form.sessdata.trim()) payload.sessdata = form.sessdata.trim()
      if (form.csrf.trim()) payload.csrf = form.csrf.trim()
      await api.updateAccount(editingAccount.value.id, payload)
      showToast('账号信息已更新', 'success')
    } else {
      if (!form.sessdata.trim() || !form.csrf.trim()) {
        modalError.value = '请填写 SESSDATA 和 bili_jct (csrf)'
        saving.value = false
        return
      }
      await api.createAccount({
        label: form.label.trim(),
        sessdata: form.sessdata.trim(),
        csrf: form.csrf.trim(),
        verify: form.verify,
      })
      showToast('B 站账号已加密保存', 'success')
    }
    modalOpen.value = false
    await loadAccounts()
  } catch (err) {
    modalError.value = err instanceof ApiClientError ? err.message : '保存失败'
  } finally {
    saving.value = false
  }
}

async function verifyAccount(acc: AccountView) {
  verifyingId.value = acc.id
  try {
    const res = await api.verifyAccount(acc.id)
    showToast(`校验成功：${res.profile.uname} (UID ${res.profile.mid})`, 'success')
    await loadAccounts()
  } catch (err) {
    showToast(err instanceof ApiClientError ? err.message : '校验失败', 'error', 4000)
  } finally {
    verifyingId.value = null
  }
}

async function removeAccount(acc: AccountView) {
  if (!window.confirm(`确定删除账号「${acc.label}」吗？\n若仍有任务关联此账号，需要先删除对应任务或更换账号。`)) {
    return
  }
  deletingId.value = acc.id
  try {
    await api.deleteAccount(acc.id)
    showToast('账号已删除', 'success')
    await loadAccounts()
  } catch (err) {
    showToast(err instanceof ApiClientError ? err.message : '删除失败', 'error', 4000)
  } finally {
    deletingId.value = null
  }
}

onMounted(loadAccounts)
</script>

<template>
  <div class="page-head">
    <div>
      <h1>B 站账号管理</h1>
      <p>凭据在服务端经 AES-256-GCM 加密存储，接口永不明文回传；同一 UID 同一时刻自动互斥防风控。</p>
    </div>
    <div class="row">
      <button class="btn" @click="showGuide = !showGuide">
        {{ showGuide ? '收起获取教程' : '如何获取 Cookie？' }}
      </button>
      <button class="btn" @click="loadAccounts" :disabled="loading">刷新</button>
      <button class="btn btn-primary" @click="openCreate">+ 添加账号</button>
    </div>
  </div>

  <div v-if="showGuide" class="card mb-12 guide-card">
    <strong>获取 SESSDATA 与 bili_jct (csrf) 步骤：</strong>
    <ol>
      <li>在浏览器登录 <code>bilibili.com</code> 后按 <code>F12</code> 打开开发者工具。</li>
      <li>切换到 <strong>Application（应用）→ Cookies → https://www.bilibili.com</strong>。</li>
      <li>分别复制 <code>SESSDATA</code> 与 <code>bili_jct</code> 的值粘贴到下方表单即可（注意 <code>SESSDATA</code> 往往带 URL 编码字符，直接复制原值即可）。</li>
    </ol>
  </div>

  <div v-if="loading && accounts.length === 0" class="card empty-box">正在加载账号列表...</div>

  <div v-else-if="accounts.length === 0" class="card empty-box">
    <p>还没有绑定任何 B 站账号。</p>
    <button class="btn btn-primary mt-8" @click="openCreate">绑定第一个账号</button>
  </div>

  <div v-else class="acc-grid">
    <div v-for="acc in accounts" :key="acc.id" class="card acc-card">
      <div class="acc-head">
        <div class="acc-identity">
          <img
            v-if="acc.bili_face"
            :src="acc.bili_face"
            alt=""
            referrerpolicy="no-referrer"
            class="avatar"
          />
          <div v-else class="avatar avatar-fallback">{{ acc.label.slice(0, 1).toUpperCase() }}</div>
          <div>
            <div class="row">
              <strong class="acc-label">{{ acc.label }}</strong>
              <span v-if="acc.bili_vip_status === 1" class="pill ok">大会员</span>
              <span v-if="acc.busy_task_id" class="pill warn">
                <span class="dot pulse" /> 发送中
              </span>
            </div>
            <div class="text-xs muted mt-4">
              <template v-if="acc.bili_uname">
                {{ acc.bili_uname }} · UID <span class="mono">{{ acc.bili_mid }}</span>
              </template>
              <template v-else>尚未校验 B 站登录态</template>
            </div>
          </div>
        </div>
      </div>

      <div class="acc-meta mt-12">
        <div>
          <span class="muted">SESSDATA 摘要：</span>
          <code class="mono">{{ acc.sessdata_hint }}</code>
        </div>
        <div>
          <span class="muted">上次校验：</span>
          <span>{{ formatTimestamp(acc.last_verified_at) }}</span>
        </div>
        <div v-if="acc.busy_task_id">
          <span class="muted">占用任务：</span>
          <RouterLink :to="`/tasks/${acc.busy_task_id}`" class="link-accent">
            查看运行中的任务 →
          </RouterLink>
        </div>
      </div>

      <div class="row mt-12">
        <button
          class="btn btn-sm"
          :disabled="verifyingId === acc.id"
          @click="verifyAccount(acc)"
        >
          {{ verifyingId === acc.id ? '校验中...' : '校验登录态' }}
        </button>
        <button class="btn btn-sm" @click="openEdit(acc)">编辑 / 更新凭据</button>
        <button
          class="btn btn-sm btn-danger"
          :disabled="Boolean(acc.busy_task_id) || deletingId === acc.id"
          :title="acc.busy_task_id ? '该账号正有运行中的任务，无法删除' : '删除账号'"
          @click="removeAccount(acc)"
        >
          删除
        </button>
      </div>
    </div>
  </div>

  <!-- 添加/编辑弹窗 -->
  <div v-if="modalOpen" class="modal-backdrop" @click.self="modalOpen = false">
    <div class="modal-box">
      <div class="card-title">
        <span>{{ editingAccount ? `编辑账号：${editingAccount.label}` : '绑定 B 站账号' }}</span>
        <button class="btn btn-sm" @click="modalOpen = false">关闭</button>
      </div>

      <div v-if="modalError" class="alert danger mb-12">{{ modalError }}</div>

      <form class="form-stack" @submit.prevent="submitModal">
        <div class="field">
          <label>备注名称</label>
          <input v-model="form.label" type="text" placeholder="例如：主号 / 弹幕小号 A" required />
        </div>

        <div class="field">
          <label>SESSDATA{{ editingAccount ? '（留空则保持原值）' : '' }}</label>
          <input
            v-model="form.sessdata"
            type="password"
            :required="!editingAccount"
            placeholder="粘贴 Cookie 中的 SESSDATA"
          />
        </div>

        <div class="field">
          <label>bili_jct / csrf{{ editingAccount ? '（留空则保持原值）' : '' }}</label>
          <input
            v-model="form.csrf"
            type="password"
            :required="!editingAccount"
            placeholder="粘贴 Cookie 中的 bili_jct"
          />
        </div>

        <label class="check-row">
          <input v-model="form.verify" type="checkbox" />
          <span>保存时立即请求 B 站接口校验登录态并拉取昵称/UID</span>
        </label>

        <div class="row mt-8" style="justify-content: flex-end">
          <button type="button" class="btn" @click="modalOpen = false">取消</button>
          <button type="submit" class="btn btn-primary" :disabled="saving">
            {{ saving ? '保存中...' : '保存' }}
          </button>
        </div>
      </form>
    </div>
  </div>
</template>

<style scoped>
.guide-card {
  font-size: 13px;
}

.guide-card ol {
  margin: 8px 0 0;
  padding-left: 20px;
  color: var(--muted);
  line-height: 1.8;
}

.acc-grid {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(330px, 1fr));
  gap: 14px;
}

.acc-card {
  display: flex;
  flex-direction: column;
  justify-content: space-between;
}

.acc-card + .acc-card {
  margin-top: 0;
}

.acc-identity {
  display: flex;
  align-items: center;
  gap: 12px;
}

.avatar {
  width: 44px;
  height: 44px;
  border-radius: 50%;
  object-fit: cover;
  border: 1px solid var(--border);
  flex-shrink: 0;
}

.avatar-fallback {
  display: flex;
  align-items: center;
  justify-content: center;
  background: var(--accent-soft);
  color: var(--accent);
  font-weight: 700;
  font-size: 17px;
}

.acc-label {
  font-size: 15px;
}

.mt-4 {
  margin-top: 4px;
}

.acc-meta {
  display: flex;
  flex-direction: column;
  gap: 5px;
  font-size: 12px;
  padding: 10px 12px;
  border-radius: 8px;
  background: var(--card-sub);
}

.link-accent {
  color: var(--accent);
  font-weight: 600;
  text-decoration: none;
}

.link-accent:hover {
  text-decoration: underline;
}

.form-stack {
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.check-row {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: 13px;
  cursor: pointer;
}
</style>
