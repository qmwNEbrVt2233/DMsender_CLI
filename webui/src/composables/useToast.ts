import { ref } from 'vue'

export type ToastKind = 'info' | 'success' | 'warn' | 'error'

const message = ref('')
const kind = ref<ToastKind>('info')
const visible = ref(false)
let timer: number | undefined

export function useToast() {
  function showToast(text: string, type: ToastKind = 'info', duration = 2800) {
    message.value = text
    kind.value = type
    visible.value = true
    if (timer !== undefined) window.clearTimeout(timer)
    timer = window.setTimeout(() => {
      visible.value = false
    }, duration)
  }

  return {
    toastMessage: message,
    toastKind: kind,
    toastVisible: visible,
    showToast,
  }
}
