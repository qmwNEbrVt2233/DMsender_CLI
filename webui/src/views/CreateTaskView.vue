<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { useRouter } from 'vue-router'
import { api, ApiClientError } from '../api/client'
import type {
  AccountView,
  AdvPermissionResult,
  ParseXmlPreviewResponse,
  VideoInfo,
  VideoTarget,
} from '../api/types'
import { useToast } from '../composables/useToast'
import {
  colorToHex,
  DANMAKU_MODES,
  formatProgressMs,
  modeShort,
  POOL_LABELS,
} from '../utils/format'

const router = useRouter()
const { showToast } = useToast()

// 账号列表
const accounts = ref<AccountView[]>([])
const accountId = ref('')

// XML 与解析参数
const xmlFileName = ref('')
const xmlContent = ref('')
const rigor = ref(true)
const timeOffsetMs = ref<string>('0')
const removeModes = ref<number[]>([8, 9])
const parsing = ref(false)
const preview = ref<ParseXmlPreviewResponse | null>(null)
const dragOver = ref(false)

// 视频目标
const targetMode = ref<'bvid' | 'cid'>('bvid')
const bvid = ref('')
const queryingVideo = ref(false)
const videoInfo = ref<VideoInfo | null>(null)
const selectedPage = ref<number>(1)
const manualCid = ref<string>('')
const pool = ref<number>(1)
const customTitle = ref('')

// mode=7 高级弹幕权限检查
const checkingAdv = ref(false)
const advResult = ref<AdvPermissionResult | null>(null)

// 创建状态
const creating = ref(false)
const formError = ref('')

const resolvedCid = computed<number | null>(() => {
  if (targetMode.value === 'cid') {
    const n = Number.parseInt(manualCid.value.trim(), 10)
    return Number.isFinite(n) && n > 0 ? n : null
  }
  const found = videoInfo.value?.pages.find((p) => p.page === selectedPage.value)
  return found ? found.cid : null
})

function toggleRemoveMode(mode: number) {
  if (removeModes.value.includes(mode)) {
    removeModes.value = removeModes.value.filter((m) => m !== mode)
  } else {
    removeModes.value = [...removeModes.value, mode].sort((a, b) => a - b)
  }
}

async function handleFile(file: File | undefined) {
  if (!file) return
  xmlFileName.value = file.name
  xmlContent.value = await file.text()
  preview.value = null
  advResult.value = null
  await runParsePreview()
}

function onFileChange(e: Event) {
  const input = e.target as HTMLInputElement
  handleFile(input.files?.[0])
}

function onDrop(e: DragEvent) {
  dragOver.value = false
  handleFile(e.dataTransfer?.files?.[0])
}

function parseOffsetValue(): number | null {
  const raw = timeOffsetMs.value.trim()
  if (!raw || raw === '0') return null
  const n = Number.parseInt(raw, 10)
  return Number.isFinite(n) ? n : null
}

async function runParsePreview() {
  formError.value = ''
  if (!xmlContent.value.trim()) {
    formError.value = '请先选择 XML 文件或粘贴 XML 内容'
    return
  }
  parsing.value = true
  try {
    preview.value = await api.parseXml({
      xml_content: xmlContent.value,
      rigor: rigor.value,
      time_offset_ms: parseOffsetValue(),
      remove_modes: removeModes.value,
      preview_limit: 50,
    })
    showToast(`解析完成：共 ${preview.value.total_count} 条弹幕`, 'success')
  } catch (err) {
    preview.value = null
    formError.value = err instanceof ApiClientError ? err.message : 'XML 解析失败'
  } finally {
    parsing.value = false
  }
}

async function fetchVideo() {
  formError.value = ''
  const raw = bvid.value.trim()
  if (!raw) {
    formError.value = '请输入 BV 号'
    return
  }
  queryingVideo.value = true
  advResult.value = null
  try {
    const info = await api.queryVideo(raw, accountId.value || undefined)
    videoInfo.value = info
    selectedPage.value = info.pages[0]?.page ?? 1
    showToast(`已获取视频：${info.title}（共 ${info.pages.length}P）`, 'success')
  } catch (err) {
    videoInfo.value = null
    formError.value = err instanceof ApiClientError ? err.message : '查询视频信息失败'
  } finally {
    queryingVideo.value = false
  }
}

async function runAdvCheck() {
  if (!accountId.value || !resolvedCid.value) {
    showToast('请先选择账号并确定视频 CID', 'warn')
    return
  }
  checkingAdv.value = true
  try {
    advResult.value = await api.checkAdvPermission(accountId.value, resolvedCid.value)
  } catch (err) {
    showToast(err instanceof ApiClientError ? err.message : '权限查询失败', 'error')
  } finally {
    checkingAdv.value = false
  }
}

async function submitTask() {
  formError.value = ''
  if (!xmlContent.value.trim()) {
    formError.value = '请先提供弹幕 XML 文件或内容'
    return
  }
  if (!accountId.value) {
    formError.value = '请选择用于发送的 B 站账号'
    return
  }

  let video: VideoTarget
  if (targetMode.value === 'bvid') {
    if (!bvid.value.trim()) {
      formError.value = '请输入目标视频的 BV 号'
      return
    }
    video = {
      type: 'bvid_page',
      bvid: bvid.value.trim(),
      page: Math.max(1, Number(selectedPage.value) || 1),
    }
  } else {
    const cidNum = Number.parseInt(manualCid.value.trim(), 10)
    if (!Number.isFinite(cidNum) || cidNum <= 0) {
      formError.value = '请输入有效的正整数 CID'
      return
    }
    video = { type: 'cid', cid: cidNum }
  }

  creating.value = true
  try {
    const res = await api.createTask({
      account_id: accountId.value,
      video,
      pool: pool.value,
      title: customTitle.value.trim() || null,
      xml_content: xmlContent.value,
      rigor: rigor.value,
      time_offset_ms: parseOffsetValue(),
      remove_modes: removeModes.value,
    })
    showToast(`任务已创建（共 ${res.task.total_count} 条弹幕）`, 'success')
    await router.push(`/tasks/${res.task.id}`)
  } catch (err) {
    formError.value = err instanceof ApiClientError ? err.message : '创建任务失败'
  } finally {
    creating.value = false
  }
}

onMounted(async () => {
  try {
    accounts.value = await api.listAccounts()
    if (accounts.value.length > 0) {
      accountId.value = accounts.value[0].id
    }
  } catch (err) {
    showToast(err instanceof ApiClientError ? err.message : '加载账号列表失败', 'error')
  }
})
</script>

<template>
  <div class="page-head">
    <div>
      <h1>新建弹幕发送任务</h1>
      <p>上传并预览 XML 弹幕、绑定目标视频与 B 站账号，创建后进入实时控制台。</p>
    </div>
    <RouterLink to="/tasks" class="btn">← 返回任务列表</RouterLink>
  </div>

  <div v-if="formError" class="alert danger mb-12">{{ formError }}</div>

  <!-- 步骤 1：XML 解析 -->
  <section class="card">
    <div class="card-title">
      <span>1. 导入并预检 XML 弹幕</span>
      <span v-if="xmlFileName" class="pill accent">{{ xmlFileName }}</span>
    </div>

    <div
      class="dropzone"
      :class="{ active: dragOver }"
      @dragover.prevent="dragOver = true"
      @dragleave="dragOver = false"
      @drop.prevent="onDrop"
    >
      <input id="xml-file-input" type="file" accept=".xml,text/xml" class="sr-only" @change="onFileChange" />
      <label for="xml-file-input" class="dropzone-label">
        <strong>点击选择 .xml 文件</strong> 或将弹幕 XML 拖拽到此处
        <span class="text-xs muted">读取后将自动调用后端解析预览（上限 16 MiB）</span>
      </label>
    </div>

    <div class="field mt-12">
      <label>或直接粘贴 XML 文本</label>
      <textarea
        v-model="xmlContent"
        rows="4"
        placeholder='<?xml version="1.0" encoding="UTF-8"?><i><d p="...">弹幕文本</d></i>'
      />
    </div>

    <div class="grid-2 mt-12">
      <div class="field">
        <label>时间轴偏移（毫秒，支持 +/-）</label>
        <input v-model="timeOffsetMs" type="text" placeholder="0" />
      </div>

      <div class="field">
        <label>严格校验</label>
        <label class="check-row" style="height: 38px">
          <input v-model="rigor" type="checkbox" />
          <span>过滤非法/空文本/越界弹幕（对应 CLI <code>--rigor</code>）</span>
        </label>
      </div>
    </div>

    <div class="field mt-12">
      <label>过滤指定弹幕模式（默认过滤 mode=8, 9）</label>
      <div class="row">
        <label v-for="m in DANMAKU_MODES" :key="m.value" class="mode-chip">
          <input
            type="checkbox"
            :checked="removeModes.includes(m.value)"
            @change="toggleRemoveMode(m.value)"
          />
          <span>{{ m.label }}</span>
        </label>
      </div>
    </div>

    <div class="row mt-12">
      <button type="button" class="btn" :disabled="parsing || !xmlContent.trim()" @click="runParsePreview">
        {{ parsing ? '解析中...' : '解析并预览弹幕' }}
      </button>
    </div>

    <div v-if="preview" class="mt-16">
      <div class="row mb-12">
        <span class="pill ok">有效弹幕 {{ preview.total_count }} 条</span>
        <span v-if="preview.has_mode7" class="pill warn">包含 mode=7 高级弹幕</span>
        <span v-if="preview.rigor_removed_count > 0" class="pill">
          严格校验剔除 {{ preview.rigor_removed_count }} 条
        </span>
        <span v-for="[m, cnt] in preview.removed_modes" :key="m" class="pill">
          已过滤 mode={{ m }}：{{ cnt }} 条
        </span>
      </div>

      <div v-if="preview.preview_items.length > 0" class="table-wrap preview-table">
        <table>
          <thead>
            <tr>
              <th>#</th>
              <th>时间</th>
              <th>模式</th>
              <th>颜色 / 字号</th>
              <th>内容（前 {{ preview.preview_items.length }} 条预览）</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="dm in preview.preview_items" :key="dm.id">
              <td class="mono muted">{{ dm.id }}</td>
              <td class="mono">{{ formatProgressMs(dm.progress) }}</td>
              <td>{{ modeShort(dm.mode) }} ({{ dm.mode }})</td>
              <td class="mono text-xs">
                <span class="color-swatch" :style="{ background: colorToHex(dm.color) }" />
                {{ colorToHex(dm.color) }} / {{ dm.fontsize }}
              </td>
              <td class="msg-cell">{{ dm.msg }}</td>
            </tr>
          </tbody>
        </table>
      </div>
    </div>
  </section>

  <!-- 步骤 2：目标视频与账号 -->
  <section class="card">
    <div class="card-title">2. 选择 B 站账号与目标视频</div>

    <div v-if="accounts.length === 0" class="alert warn mb-12">
      当前尚未绑定 B 站账号，请先
      <RouterLink to="/accounts" style="font-weight: 700; text-decoration: underline">
        前往账号管理页绑定账号
      </RouterLink>
      。
    </div>

    <div class="grid-2">
      <div class="field">
        <label>发送使用的 B 站账号</label>
        <select v-model="accountId" :disabled="accounts.length === 0">
          <option v-for="acc in accounts" :key="acc.id" :value="acc.id">
            {{ acc.label }}{{ acc.bili_uname ? ` (${acc.bili_uname})` : '' }}
            {{ acc.busy_task_id ? ' [占用中]' : '' }}
          </option>
        </select>
      </div>

      <div class="field">
        <label>目标弹幕池</label>
        <select v-model.number="pool">
          <option v-for="(label, val) in POOL_LABELS" :key="val" :value="Number(val)">
            {{ label }}
          </option>
        </select>
      </div>
    </div>

    <div class="row mt-16">
      <button
        type="button"
        class="btn btn-sm"
        :class="{ 'btn-primary': targetMode === 'bvid' }"
        @click="targetMode = 'bvid'"
      >
        按 BV 号 + 分 P
      </button>
      <button
        type="button"
        class="btn btn-sm"
        :class="{ 'btn-primary': targetMode === 'cid' }"
        @click="targetMode = 'cid'"
      >
        直接指定 CID
      </button>
    </div>

    <div v-if="targetMode === 'bvid'" class="mt-12">
      <div class="grid-2">
        <div class="field">
          <label>视频 BV 号</label>
          <div class="row">
            <input
              v-model="bvid"
              type="text"
              placeholder="例如：BV1xx411c7mD"
              style="flex: 1"
              @keyup.enter="fetchVideo"
            />
            <button type="button" class="btn" :disabled="queryingVideo" @click="fetchVideo">
              {{ queryingVideo ? '查询中...' : '查询分 P' }}
            </button>
          </div>
        </div>

        <div class="field">
          <label>目标分 P</label>
          <select v-if="videoInfo && videoInfo.pages.length > 0" v-model.number="selectedPage">
            <option v-for="p in videoInfo.pages" :key="p.cid" :value="p.page">
              P{{ p.page }} · {{ p.part || '默认分 P' }} (cid: {{ p.cid }})
            </option>
          </select>
          <input v-else v-model.number="selectedPage" type="number" min="1" placeholder="1" />
        </div>
      </div>

      <div v-if="videoInfo" class="alert info mt-12 text-sm">
        视频标题：<strong>{{ videoInfo.title }}</strong>（共 {{ videoInfo.pages.length }} 个分 P）
      </div>
    </div>

    <div v-else class="field mt-12" style="max-width: 360px">
      <label>视频 CID</label>
      <input v-model="manualCid" type="number" min="1" placeholder="输入分 P 的数字 CID" />
    </div>

    <div class="field mt-12" style="max-width: 520px">
      <label>自定义任务标题（可选）</label>
      <input v-model="customTitle" type="text" placeholder="留空则自动使用视频/分 P 标题" />
    </div>

    <!-- mode=7 权限预检 -->
    <div v-if="preview?.has_mode7" class="adv-box mt-16">
      <div class="row-between">
        <div>
          <strong>检测到 mode=7 高级弹幕</strong>
          <div class="text-xs muted">建议创建前先检查所选账号在该视频下的高级弹幕发送权限。</div>
        </div>
        <button
          type="button"
          class="btn btn-sm"
          :disabled="checkingAdv || !accountId || !resolvedCid"
          @click="runAdvCheck"
        >
          {{ checkingAdv ? '检测中...' : '检测高级弹幕权限' }}
        </button>
      </div>

      <div v-if="advResult" class="mt-8 text-sm">
        <div v-if="advResult.status === 'granted'" class="alert ok">
          已拥有高级弹幕权限（已购买：{{ advResult.data.hasBuy ? '是' : '否' }}，需硬币：{{ advResult.data.coins }}）
        </div>
        <div v-else-if="advResult.status === 'denied'" class="alert warn">
          当前账号无该视频高级弹幕权限（是否开放申请：{{ advResult.data.accept ? '是' : '否' }}，需硬币：{{ advResult.data.coins }}）。仍可选择继续创建任务。
        </div>
        <div v-else-if="advResult.status === 'need_re_auth'" class="alert danger">
          账号凭据已失效，请先前往账号管理更新 SESSDATA / bili_jct。
        </div>
        <div v-else class="alert danger">检测出错：{{ advResult.message }}</div>
      </div>
    </div>
  </section>

  <!-- 提交栏 -->
  <div class="card row-between">
    <div class="text-sm muted">
      <template v-if="preview">
        即将创建包含 <strong>{{ preview.total_count }}</strong> 条弹幕的任务（创建后不会自动开始发送）。
      </template>
      <template v-else>创建后可在任务控制台配置发送间隔、断点续传和交互模式。</template>
    </div>
    <button
      type="button"
      class="btn btn-primary"
      :disabled="creating || accounts.length === 0 || !xmlContent.trim()"
      @click="submitTask"
    >
      {{ creating ? '创建中...' : '确认创建任务' }}
    </button>
  </div>
</template>

<style scoped>
.sr-only {
  position: absolute;
  width: 1px;
  height: 1px;
  overflow: hidden;
  clip: rect(0, 0, 0, 0);
}

.dropzone {
  border: 2px dashed var(--border);
  border-radius: 10px;
  padding: 22px 16px;
  text-align: center;
  background: var(--bg);
  transition: all 0.15s ease;
}

.dropzone.active,
.dropzone:hover {
  border-color: var(--accent);
  background: var(--accent-soft);
}

.dropzone-label {
  display: flex;
  flex-direction: column;
  gap: 4px;
  cursor: pointer;
  font-size: 14px;
}

.mode-chip {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  font-size: 12px;
  padding: 5px 9px;
  border-radius: 8px;
  background: var(--card-sub);
  border: 1px solid var(--border);
  cursor: pointer;
}

.check-row {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: 13px;
  cursor: pointer;
}

.preview-table {
  max-height: 300px;
  overflow-y: auto;
}

.msg-cell {
  max-width: 420px;
  word-break: break-all;
}

.adv-box {
  padding: 14px;
  border-radius: 10px;
  background: var(--card-sub);
  border: 1px solid var(--border);
}
</style>
