<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { api, ApiClientError } from '../api/client'
import { useAuth } from '../stores/auth'
import { useToast } from '../composables/useToast'

const router = useRouter()
const route = useRoute()
const { state, setSession, refreshAuthStatus } = useAuth()
const { showToast } = useToast()

const mode = ref<'login' | 'register'>('login')
const username = ref('')
const password = ref('')
const confirmPassword = ref('')
const loadingStatus = ref(true)
const submitting = ref(false)
const error = ref('')

const isPlainHttpRemote = computed(() => {
  if (typeof window === 'undefined') return false
  const { protocol, hostname } = window.location
  return (
    protocol === 'http:' &&
    hostname !== 'localhost' &&
    hostname !== '127.0.0.1' &&
    hostname !== '[::1]'
  )
})

const canRegister = computed(() => state.status?.can_register ?? false)
const needsInitAdmin = computed(() => state.status !== null && !state.status.initialized)

onMounted(async () => {
  loadingStatus.value = true
  try {
    const st = await refreshAuthStatus()
    if (!st.initialized) {
      mode.value = 'register'
    }
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : '无法连接到 dmsender-server'
  } finally {
    loadingStatus.value = false
  }
})

async function submit() {
  error.value = ''
  const u = username.value.trim()
  if (!u || !password.value) {
    error.value = '请输入用户名和密码'
    return
  }
  if (mode.value === 'register') {
    if (password.value !== confirmPassword.value) {
      error.value = '两次输入的密码不一致'
      return
    }
  }

  submitting.value = true
  try {
    const res =
      mode.value === 'register'
        ? await api.register(u, password.value)
        : await api.login(u, password.value)
    setSession(res)
    showToast(mode.value === 'register' ? `欢迎，${res.user.username}！` : '登录成功', 'success')
    const redirect = typeof route.query.redirect === 'string' ? route.query.redirect : '/tasks'
    await router.replace(redirect || '/tasks')
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : '请求失败，请检查网络'
  } finally {
    submitting.value = false
  }
}
</script>

<template>
  <div class="login-wrap">
    <div class="card login-card">
      <div class="login-head">
        <div class="brand-badge">DM</div>
        <h1>DMsender 控制台</h1>
        <p>多账号 B 站弹幕任务调度与实时交互面板</p>
      </div>

      <div v-if="isPlainHttpRemote" class="alert warn mb-12 text-xs">
        当前通过明文 HTTP 访问。B 站凭据在服务端虽已 AES-256-GCM 加密存储，但在公网明文传输存在风险，建议后续接入 HTTPS 或通过内网隧道使用。
      </div>

      <div v-if="needsInitAdmin" class="alert info mb-12">
        <strong>首次启动初始化：</strong>当前服务器尚无用户，第一个注册的账号将自动成为管理员（<code>admin</code>）。
      </div>

      <div v-if="canRegister && !needsInitAdmin" class="tab-bar mb-12">
        <button
          type="button"
          class="tab-btn"
          :class="{ active: mode === 'login' }"
          @click="mode = 'login'; error = ''"
        >
          登录
        </button>
        <button
          type="button"
          class="tab-btn"
          :class="{ active: mode === 'register' }"
          @click="mode = 'register'; error = ''"
        >
          注册新用户
        </button>
      </div>

      <div v-if="error" class="alert danger mb-12">{{ error }}</div>

      <form class="form-stack" @submit.prevent="submit">
        <div class="field">
          <label for="login-username">用户名</label>
          <input
            id="login-username"
            v-model="username"
            type="text"
            autocomplete="username"
            placeholder="3~32 位字母、数字、下划线或连字符"
            required
          />
        </div>

        <div class="field">
          <label for="login-password">密码</label>
          <input
            id="login-password"
            v-model="password"
            type="password"
            :autocomplete="mode === 'register' ? 'new-password' : 'current-password'"
            placeholder="6~128 位字符"
            required
          />
        </div>

        <div v-if="mode === 'register'" class="field">
          <label for="login-confirm">确认密码</label>
          <input
            id="login-confirm"
            v-model="confirmPassword"
            type="password"
            autocomplete="new-password"
            placeholder="再次输入密码"
            required
          />
        </div>

        <button
          type="submit"
          class="btn btn-primary submit-btn"
          :disabled="submitting || loadingStatus"
        >
          {{
            submitting
              ? '提交中...'
              : needsInitAdmin
                ? '创建管理员账号并进入'
                : mode === 'register'
                  ? '注册并登录'
                  : '登录'
          }}
        </button>
      </form>

      <p v-if="!loadingStatus && !canRegister" class="text-xs muted mt-12" style="text-align: center">
        当前服务器已关闭公开注册，仅支持已有账号登录。
      </p>
    </div>
  </div>
</template>

<style scoped>
.login-wrap {
  min-height: calc(100vh - 150px);
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 20px 0;
}

.login-card {
  width: 100%;
  max-width: 420px;
  padding: 28px;
}

.login-head {
  text-align: center;
  margin-bottom: 20px;
}

.brand-badge {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 46px;
  height: 46px;
  border-radius: 12px;
  background: var(--accent);
  color: #fff;
  font-weight: 800;
  font-size: 18px;
  letter-spacing: -0.5px;
  margin-bottom: 10px;
}

.login-head h1 {
  margin: 0;
  font-size: 21px;
}

.login-head p {
  margin: 4px 0 0;
  font-size: 13px;
  color: var(--muted);
}

.tab-bar {
  display: grid;
  grid-template-columns: 1fr 1fr;
  gap: 6px;
  padding: 4px;
  background: var(--card-sub);
  border: 1px solid var(--border);
  border-radius: 10px;
}

.tab-btn {
  border: none;
  background: transparent;
  color: var(--muted);
  font-weight: 600;
  font-size: 13px;
  padding: 7px 10px;
  border-radius: 7px;
  cursor: pointer;
}

.tab-btn.active {
  background: var(--card);
  color: var(--text);
  box-shadow: 0 1px 4px rgba(0, 0, 0, 0.08);
}

.form-stack {
  display: flex;
  flex-direction: column;
  gap: 13px;
}

.submit-btn {
  width: 100%;
  padding: 10px 16px;
  margin-top: 4px;
}
</style>
