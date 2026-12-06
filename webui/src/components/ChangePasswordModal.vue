<script setup lang="ts">
import { ref } from 'vue'
import { api, ApiClientError } from '../api/client'
import { useToast } from '../composables/useToast'

const emit = defineEmits<{
  close: []
}>()

const { showToast } = useToast()

const currentPassword = ref('')
const newPassword = ref('')
const confirmPassword = ref('')
const submitting = ref(false)
const error = ref('')

async function submit() {
  error.value = ''
  if (!currentPassword.value) {
    error.value = '请输入当前密码'
    return
  }
  if (newPassword.value.length < 6 || newPassword.value.length > 128) {
    error.value = '新密码长度需在 6~128 个字符之间'
    return
  }
  if (newPassword.value !== confirmPassword.value) {
    error.value = '两次输入的新密码不一致'
    return
  }

  submitting.value = true
  try {
    await api.changePassword(currentPassword.value, newPassword.value)
    showToast('密码已更新', 'success')
    emit('close')
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : '修改密码失败'
  } finally {
    submitting.value = false
  }
}
</script>

<template>
  <div class="modal-backdrop" @click.self="emit('close')">
    <div class="modal-box">
      <div class="card-title">
        <span>修改登录密码</span>
        <button class="btn btn-sm" @click="emit('close')">关闭</button>
      </div>

      <div v-if="error" class="alert danger mb-12">{{ error }}</div>

      <form class="form-stack" @submit.prevent="submit">
        <div class="field">
          <label for="cur-pw">当前密码</label>
          <input
            id="cur-pw"
            v-model="currentPassword"
            type="password"
            autocomplete="current-password"
            required
          />
        </div>
        <div class="field">
          <label for="new-pw">新密码（6~128 位）</label>
          <input
            id="new-pw"
            v-model="newPassword"
            type="password"
            autocomplete="new-password"
            required
          />
        </div>
        <div class="field">
          <label for="confirm-pw">确认新密码</label>
          <input
            id="confirm-pw"
            v-model="confirmPassword"
            type="password"
            autocomplete="new-password"
            required
          />
        </div>

        <div class="row mt-12" style="justify-content: flex-end">
          <button type="button" class="btn" @click="emit('close')">取消</button>
          <button type="submit" class="btn btn-primary" :disabled="submitting">
            {{ submitting ? '提交中...' : '确认修改' }}
          </button>
        </div>
      </form>
    </div>
  </div>
</template>

<style scoped>
.form-stack {
  display: flex;
  flex-direction: column;
  gap: 12px;
}
</style>
