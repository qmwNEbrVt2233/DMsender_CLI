<script setup lang="ts">
import { reactive, ref, watch } from 'vue'
import type { DanmakuPatch, DanmakuTask } from '../api/types'
import { colorToHex, DANMAKU_MODES, hexToColor } from '../utils/format'

const props = defineProps<{
  item: DanmakuTask
  saving?: boolean
}>()

const emit = defineEmits<{
  close: []
  save: [patch: DanmakuPatch]
}>()

const form = reactive({
  mode: props.item.mode,
  msg: props.item.msg,
  progress: props.item.progress,
  colorHex: colorToHex(props.item.color),
  fontsize: props.item.fontsize,
})

const localError = ref('')

watch(
  () => props.item,
  (next) => {
    form.mode = next.mode
    form.msg = next.msg
    form.progress = next.progress
    form.colorHex = colorToHex(next.color)
    form.fontsize = next.fontsize
    localError.value = ''
  },
)

function submit() {
  localError.value = ''
  if (!form.msg.trim()) {
    localError.value = '弹幕内容不能为空'
    return
  }
  emit('save', {
    mode: Number(form.mode),
    msg: form.msg,
    progress: Math.max(0, Math.round(Number(form.progress) || 0)),
    color: hexToColor(form.colorHex),
    fontsize: Math.max(1, Math.min(255, Math.round(Number(form.fontsize) || 25))),
  })
}
</script>

<template>
  <div class="modal-backdrop" @click.self="emit('close')">
    <div class="modal-box">
      <div class="card-title">
        <span>编辑弹幕 #{{ item.id }}</span>
        <button class="btn btn-sm" @click="emit('close')">关闭</button>
      </div>

      <div v-if="localError" class="alert danger mb-12">{{ localError }}</div>

      <form class="form-stack" @submit.prevent="submit">
        <div class="field">
          <label>弹幕内容</label>
          <textarea v-model="form.msg" rows="3" required />
        </div>

        <div class="grid-2">
          <div class="field">
            <label>弹幕模式</label>
            <select v-model.number="form.mode">
              <option v-for="m in DANMAKU_MODES" :key="m.value" :value="m.value">
                {{ m.label }}
              </option>
            </select>
          </div>

          <div class="field">
            <label>出现时间（毫秒）</label>
            <input v-model.number="form.progress" type="number" min="0" step="100" required />
          </div>
        </div>

        <div class="grid-2">
          <div class="field">
            <label>字体大小</label>
            <input v-model.number="form.fontsize" type="number" min="1" max="255" required />
          </div>

          <div class="field">
            <label>颜色（Hex）</label>
            <div class="row">
              <input v-model="form.colorHex" type="color" class="color-input" />
              <input v-model="form.colorHex" type="text" class="mono" style="flex: 1" />
            </div>
          </div>
        </div>

        <div class="row mt-12" style="justify-content: flex-end">
          <button type="button" class="btn" @click="emit('close')">取消</button>
          <button type="submit" class="btn btn-primary" :disabled="saving">
            {{ saving ? '保存中...' : '保存修改' }}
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

.color-input {
  width: 44px;
  height: 38px;
  padding: 2px;
  border-radius: 8px;
  border: 1px solid var(--border);
  background: var(--bg);
  cursor: pointer;
}
</style>
