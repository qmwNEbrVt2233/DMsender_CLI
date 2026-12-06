<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { api } from './api/client'
import ChangePasswordModal from './components/ChangePasswordModal.vue'
import { useToast } from './composables/useToast'
import { useAuth } from './stores/auth'

const route = useRoute()
const router = useRouter()
const { state, isAuthenticated, clearSession } = useAuth()
const { toastMessage, toastKind, toastVisible, showToast } = useToast()

const serverVersion = ref('')
const showPasswordModal = ref(false)
const theme = ref<'light' | 'dark'>('light')

const portalUrl = import.meta.env.VITE_PORTAL_URL || (import.meta.env.BASE_URL.startsWith('/tools/') ? '/' : '')
const portalLabel = import.meta.env.VITE_PORTAL_LABEL || '返回云端空间'

function applyTheme(next: 'light' | 'dark') {
  theme.value = next
  document.documentElement.setAttribute('data-theme', next)
  localStorage.setItem('dmsender_theme', next)
}

function toggleTheme() {
  applyTheme(theme.value === 'dark' ? 'light' : 'dark')
}

async function logout() {
  clearSession()
  showToast('已退出登录', 'info')
  await router.replace({ name: 'login' })
}

const isTasksRoute = computed(
  () => route.path === '/tasks' || (route.path.startsWith('/tasks/') && route.path !== '/tasks/new'),
)

onMounted(async () => {
  const saved = localStorage.getItem('dmsender_theme')
  if (saved === 'dark' || saved === 'light') {
    applyTheme(saved)
  } else {
    const prefersDark = window.matchMedia?.('(prefers-color-scheme: dark)').matches
    applyTheme(prefersDark ? 'dark' : 'light')
  }

  try {
    const h = await api.health()
    serverVersion.value = h.version
  } catch {
    // ignore
  }
})
</script>

<template>
  <div class="shell">
    <header class="topbar">
      <div class="container topbar-inner">
        <div class="row">
          <RouterLink to="/tasks" class="brand">
            <span class="brand-dot">DM</span>
            <span>DMsender</span>
            <span v-if="serverVersion" class="ver-tag">v{{ serverVersion }}</span>
          </RouterLink>

          <nav v-if="isAuthenticated" class="nav">
            <RouterLink to="/tasks" class="nav-link" :class="{ active: isTasksRoute }">
              任务中心
            </RouterLink>
            <RouterLink
              to="/tasks/new"
              class="nav-link"
              :class="{ active: route.path === '/tasks/new' }"
            >
              新建任务
            </RouterLink>
            <RouterLink
              to="/accounts"
              class="nav-link"
              :class="{ active: route.path === '/accounts' }"
            >
              B 站账号
            </RouterLink>
          </nav>
        </div>

        <div class="row">
          <a v-if="portalUrl" :href="portalUrl" class="nav-link portal-link">
            {{ portalLabel }} ↗
          </a>

          <button class="btn btn-sm" title="切换深浅色主题" @click="toggleTheme">
            {{ theme === 'dark' ? '☀️ 浅色' : '🌙 深色' }}
          </button>

          <template v-if="isAuthenticated">
            <button class="btn btn-sm" @click="showPasswordModal = true">
              {{ state.user?.username ?? '账号' }} · 改密码
            </button>
            <button class="btn btn-sm btn-danger" @click="logout">退出</button>
          </template>
        </div>
      </div>
    </header>

    <main class="container main-body">
      <RouterView />
    </main>

    <footer class="container footer">
      <span>DMsender WebUI · 多人多账号 B 站弹幕任务调度系统</span>
      <span v-if="serverVersion" class="mono">dmsender-server v{{ serverVersion }}</span>
    </footer>

    <ChangePasswordModal v-if="showPasswordModal" @close="showPasswordModal = false" />

    <div class="toast" :class="[toastKind, { show: toastVisible }]">{{ toastMessage }}</div>
  </div>
</template>

<style scoped>
.shell {
  min-height: 100vh;
  display: flex;
  flex-direction: column;
}

.topbar {
  position: sticky;
  top: 0;
  z-index: 30;
  background: color-mix(in srgb, var(--card) 88%, transparent);
  backdrop-filter: blur(10px);
  border-bottom: 1px solid var(--border);
}

.topbar-inner {
  min-height: 58px;
  padding-top: 6px;
  padding-bottom: 6px;
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
}

.brand {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  font-weight: 800;
  font-size: 15px;
  text-decoration: none;
  margin-right: 8px;
}

.brand-dot {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 28px;
  height: 28px;
  border-radius: 8px;
  background: var(--accent);
  color: #fff;
  font-size: 12px;
  font-weight: 800;
}

.ver-tag {
  font-size: 11px;
  font-weight: 600;
  color: var(--muted);
  background: var(--card-sub);
  border: 1px solid var(--border);
  padding: 1px 6px;
  border-radius: 6px;
}

.nav {
  display: flex;
  align-items: center;
  gap: 4px;
}

.nav-link {
  padding: 6px 11px;
  border-radius: 8px;
  font-size: 13px;
  font-weight: 600;
  color: var(--muted);
  text-decoration: none;
  white-space: nowrap;
  transition: all 0.15s ease;
}

.nav-link:hover {
  color: var(--text);
  background: var(--card-sub);
}

.nav-link.active {
  color: var(--accent);
  background: var(--accent-soft);
}

.portal-link {
  border: 1px solid var(--border);
}

.main-body {
  flex: 1;
  width: 100%;
  padding-top: 24px;
  padding-bottom: 44px;
}

.footer {
  width: 100%;
  padding-top: 14px;
  padding-bottom: 22px;
  border-top: 1px solid var(--border);
  display: flex;
  flex-wrap: wrap;
  justify-content: space-between;
  gap: 8px;
  font-size: 12px;
  color: var(--muted);
}

.toast {
  position: fixed;
  right: 18px;
  bottom: 18px;
  background: var(--text);
  color: var(--bg);
  padding: 10px 15px;
  border-radius: 10px;
  font-size: 13px;
  font-weight: 600;
  opacity: 0;
  pointer-events: none;
  transform: translateY(10px);
  transition: all 0.2s ease;
  z-index: 99;
  max-width: 420px;
  box-shadow: 0 8px 24px rgba(0, 0, 0, 0.22);
}

.toast.success {
  background: var(--ok);
  color: #fff;
}

.toast.warn {
  background: var(--warn);
  color: #fff;
}

.toast.error {
  background: var(--danger);
  color: #fff;
}

.toast.show {
  opacity: 1;
  transform: translateY(0);
}
</style>
