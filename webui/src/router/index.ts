import { createRouter, createWebHistory } from 'vue-router'
import { bootstrapAuth, setUnauthorizedRedirect, useAuth } from '../stores/auth'
import LoginView from '../views/LoginView.vue'
import TasksView from '../views/TasksView.vue'
import CreateTaskView from '../views/CreateTaskView.vue'
import TaskDetailView from '../views/TaskDetailView.vue'
import AccountsView from '../views/AccountsView.vue'

const router = createRouter({
  history: createWebHistory(import.meta.env.BASE_URL),
  routes: [
    {
      path: '/login',
      name: 'login',
      component: LoginView,
      meta: { title: '登录', public: true },
    },
    { path: '/', redirect: '/tasks' },
    { path: '/tasks', name: 'tasks', component: TasksView, meta: { title: '任务中心' } },
    { path: '/tasks/new', name: 'create-task', component: CreateTaskView, meta: { title: '新建任务' } },
    { path: '/tasks/:id', name: 'task-detail', component: TaskDetailView, meta: { title: '任务控制台' } },
    { path: '/accounts', name: 'accounts', component: AccountsView, meta: { title: 'B 站账号管理' } },
    { path: '/:pathMatch(.*)*', redirect: '/tasks' },
  ],
})

setUnauthorizedRedirect(() => {
  if (router.currentRoute.value.name !== 'login') {
    void router.replace({
      name: 'login',
      query: { redirect: router.currentRoute.value.fullPath },
    })
  }
})

router.beforeEach(async (to) => {
  await bootstrapAuth()
  const { isAuthenticated } = useAuth()
  const isPublic = Boolean(to.meta.public)

  if (!isPublic && !isAuthenticated.value) {
    return { name: 'login', query: { redirect: to.fullPath } }
  }
  if (to.name === 'login' && isAuthenticated.value) {
    return { name: 'tasks' }
  }
  return true
})

router.afterEach((to) => {
  const title = to.meta.title as string | undefined
  document.title = title ? `${title} · DMsender` : 'DMsender WebUI'
})

export default router
