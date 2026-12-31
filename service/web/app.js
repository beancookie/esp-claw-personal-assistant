'use strict';

const API_HEADER = { 'X-Requested-With': 'esp-claw-hub' };
const DEVICE_URL_STORAGE_KEY = 'esp-claw-hub-device-url';
const THEME_STORAGE_KEY = 'esp-claw-hub-theme';
const REQUEST_FILTER_STORAGE_KEY = 'esp-claw-hub-request-filters';
const LEGACY_STORAGE_KEYS = [
  ['esp-claw-tts-device-url', DEVICE_URL_STORAGE_KEY],
  ['esp-claw-tts-theme', THEME_STORAGE_KEY],
  ['esp-claw-tts-request-filters', REQUEST_FILTER_STORAGE_KEY],
];
const DEFAULT_REQUEST_PAGE_LIMIT = 20;
const REQUEST_PAGE_LIMITS = [20, 50, 100, 200, 500];
const REQUEST_EXPORT_PAGE_SIZE = 500;
const TAB_NAMES = ['overview', 'settings', 'coding', 'preview', 'requests', 'diagnostics', 'device'];
const DEVICE_SUBTAB_NAMES = ['page', 'mcp', 'backup', 'music', 'gif'];
const MAX_DEVICE_MUSIC_BYTES = 64 * 1024 * 1024;
const MAX_DEVICE_GIF_BYTES = 20 * 1024 * 1024;
const SETTINGS_DEFAULTS = {
  default_engine: 'mili',
  default_voice: 'zh-CN-XiaoxiaoNeural',
  mili_default_voice: 'suqing',
  mili_concurrency: 1,
  mili_default_speed: 1,
  edge_default_speed: 1,
  edge_pitch_hz: 0,
  edge_volume_percent: 0,
  default_max_chars: 300,
  default_summary_strategy: 'truncate',
  default_response_format: 'wav',
  first_segment_chars: 30,
  segment_chars: 55,
  edge_concurrency: 3,
  cache_ttl_s: 120,
  cache_max_bytes: 32 * 1048576,
  requests_max_count: 100,
  requests_max_bytes: 64 * 1048576,
  persistent_cache_enabled: false,
  persistent_cache_ttl_s: 168 * 3600,
  persistent_cache_max_bytes: 256 * 1048576,
  coding_enabled: false,
  coding_opencode_url: 'http://127.0.0.1:4096',
  coding_project_dir: '',
};

const $ = (id) => document.getElementById(id);

let activeTab = 'overview';
let activeDeviceSubtab = 'page';

let currentSettings = null;
let settingsDirty = false;
let settingsBaseline = '';
let codingDirty = false;
let codingBaseline = '';
let codingConfigs = [];
let codingConfigsMax = 50;
let codingConfigsMaxMonitored = 16;
let previewEngineInitialized = false;
let previewSpeedAuto = true;
let voices = [];
let previewUrl = null;
let previewing = false;
let lastStartedMs = null;
let lastAutostartSupported = false;
let shuttingDown = false;
let liveBusy = false;
let liveTimer = null;
let logsTimer = null;
let logsPaused = false;
let logsAutoFollow = true;
let logsLoading = false;
let lastLogsText = '';
let deviceLogsPaused = false;
let deviceLogsAutoFollow = true;
let deviceLogsLoading = false;
let lastDeviceLogsText = '';
let deviceFrameTimer = null;
let deviceFrameScrollGuardTimer = null;
let deviceFrameAnchorY = 0;
let deviceProbeFailedTarget = '';
let deviceMcpLoading = false;
let deviceMcpBusy = false;
let deviceMcpStatusSeq = 0;
let deviceMcpConfigs = [];
let deviceMcpSelectedId = '';
let deviceMcpEditorMode = null;
let deviceMcpEditorOriginalId = null;
let deviceBackupLoading = false;
let deviceBackupActionBusy = false;
let deviceBackupPollTimer = null;
let deviceBackupActiveId = null;
let deviceBackups = [];
let deviceMusicLoading = false;
let deviceMusicUploading = false;
let deviceMusicLoadSeq = 0;
let deviceMusicFiles = [];
let deviceMusicPending = [];
let deviceMusicUploads = [];
let deviceGifLoading = false;
let deviceGifUploading = false;
let deviceGifDeleting = false;
let deviceGifLoadSeq = 0;
let deviceGifInfo = null;
let deviceGifPending = null;
const requestNodeCaches = { row: new Map(), card: new Map() };
const expandedRequestIds = new Set();
const requestDetailStates = new Map();
const selectedRequestIds = new Set();
let requestFilter = createDefaultRequestFilter();
let requestOffset = 0;
let requestLimit = DEFAULT_REQUEST_PAGE_LIMIT;
let requestTotal = 0;
let requestItems = [];
let detailRequestId = null;
let detailReturnFocus = null;

function migrateLegacyStorage() {
  try {
    for (const [legacyKey, newKey] of LEGACY_STORAGE_KEYS) {
      const legacyValue = window.localStorage.getItem(legacyKey);
      if (legacyValue == null) continue;
      if (window.localStorage.getItem(newKey) == null) {
        window.localStorage.setItem(newKey, legacyValue);
      }
      window.localStorage.removeItem(legacyKey);
    }
  } catch {
    // Ignore storage failures (private mode, quota, embedded browser policy).
  }
}

migrateLegacyStorage();

function readStorage(key) {
  try {
    return window.localStorage.getItem(key);
  } catch {
    return null;
  }
}

function writeStorage(key, value) {
  try {
    if (value == null) window.localStorage.removeItem(key);
    else window.localStorage.setItem(key, value);
  } catch {
    // Ignore storage failures (private mode, quota, embedded browser policy).
  }
}

function createDefaultRequestFilter() {
  return {
    q: '',
    format: '',
    status: '',
    fromDate: '',
    toDate: '',
    sort: 'time',
    order: 'desc',
  };
}

function timestampSlug(date = new Date()) {
  const pad = (value) => String(value).padStart(2, '0');
  return `${date.getFullYear()}${pad(date.getMonth() + 1)}${pad(date.getDate())}-${pad(date.getHours())}${pad(date.getMinutes())}${pad(date.getSeconds())}`;
}

function downloadBlob(blob, filename) {
  const url = URL.createObjectURL(blob);
  const link = document.createElement('a');
  link.href = url;
  link.download = filename;
  link.style.display = 'none';
  document.body.appendChild(link);
  link.click();
  link.remove();
  window.setTimeout(() => URL.revokeObjectURL(url), 1500);
}

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

function formatBytes(bytes) {
  const value = Number(bytes) || 0;
  if (value < 1024) return `${value} B`;
  if (value < 1024 * 1024) return `${(value / 1024).toFixed(1)} KiB`;
  return `${(value / (1024 * 1024)).toFixed(2)} MiB`;
}

function formatUptime(seconds) {
  const total = Math.max(0, Math.floor(Number(seconds) || 0));
  const days = Math.floor(total / 86400);
  const hours = Math.floor((total % 86400) / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  const secs = total % 60;
  if (days > 0) return `${days} 天 ${hours} 小时 ${minutes} 分`;
  if (hours > 0) return `${hours} 小时 ${minutes} 分 ${secs} 秒`;
  if (minutes > 0) return `${minutes} 分 ${secs} 秒`;
  return `${secs} 秒`;
}

function formatClock(ms) {
  if (!ms) return '-';
  const date = new Date(Number(ms));
  const pad = (value) => String(value).padStart(2, '0');
  return `${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`;
}

function shortenPath(path, maxChars = 24) {
  const full = String(path || '').trim();
  if (!full) return '';
  if (full.length <= maxChars) return full;

  const isWindows = /^[A-Za-z]:[\\/]/.test(full);
  const sep = full.includes('\\') ? '\\' : '/';
  const prefix = isWindows ? full.slice(0, 3) : full.startsWith('/') ? '/' : '';
  const rest = isWindows ? full.slice(3) : full.replace(/^\/+/, '');
  const parts = rest.split(/[\\/]+/).filter(Boolean);
  if (parts.length <= 1) {
    const available = Math.max(6, maxChars - prefix.length - 1);
    const name = parts[0] || rest;
    return `${prefix}${name.slice(0, available)}…`;
  }

  const head = prefix + parts[0];
  let tailParts = [];
  for (let index = parts.length - 1; index >= 1; index -= 1) {
    const next = [parts[index], ...tailParts];
    const candidate = `${head}${sep}…${sep}${next.join(sep)}`;
    if (candidate.length > maxChars && tailParts.length > 0) break;
    tailParts = next;
  }
  const candidate = `${head}${sep}…${sep}${tailParts.join(sep)}`;
  if (candidate.length <= maxChars) return candidate;

  const last = parts[parts.length - 1];
  const available = Math.max(4, maxChars - head.length - sep.length - 1 - sep.length - 1);
  return `${head}${sep}…${sep}${last.slice(0, available)}…`;
}

function setPathValue(id, fullPath, emptyText = '-') {
  const node = $(id);
  if (!node) return;
  const full = fullPath ? String(fullPath) : '';
  const display = full ? shortenPath(full) : emptyText;
  node.textContent = display;
  node.dataset.full = full;
  node.title = full || emptyText;
  const button = document.querySelector(`[data-copy="${id}"]`);
  if (button) {
    button.classList.toggle('hidden', !full);
    button.disabled = !full;
  }
}

async function copyText(text) {
  if (navigator.clipboard && window.isSecureContext) {
    try {
      await navigator.clipboard.writeText(text);
      return;
    } catch {
      // Fall through to the legacy copy path.
    }
  }
  const helper = document.createElement('textarea');
  helper.value = text;
  helper.setAttribute('readonly', '');
  helper.style.position = 'fixed';
  helper.style.top = '0';
  helper.style.left = '-9999px';
  document.body.appendChild(helper);
  helper.select();
  try {
    if (!document.execCommand('copy')) throw new Error('copy failed');
  } finally {
    helper.remove();
  }
}

async function copyFromButton(button) {
  const target = $(button.dataset.copy || '');
  const full = target?.dataset.full || '';
  if (!full) return;
  try {
    await copyText(full);
    toast(`${button.dataset.copyLabel || '路径'}已复制`, 'success');
  } catch {
    toast('复制失败，请手动复制路径', 'error');
  }
}

let confirmResolver = null;
let confirmReturnFocus = null;

function closeConfirmDialog(result) {
  const modal = $('confirm-modal');
  if (!modal || modal.classList.contains('hidden')) return;
  modal.classList.add('hidden');
  const resolver = confirmResolver;
  confirmResolver = null;
  const focusTarget = confirmReturnFocus;
  confirmReturnFocus = null;
  if (focusTarget && typeof focusTarget.focus === 'function') {
    focusTarget.focus({ preventScroll: true });
  }
  if (resolver) resolver(result);
}

function confirmAction(message, options = {}) {
  const modal = $('confirm-modal');
  if (!modal) return Promise.resolve(false);
  if (confirmResolver) closeConfirmDialog(false);
  const title = $('confirm-title');
  const messageNode = $('confirm-message');
  const okButton = $('confirm-ok-btn');
  const cancelButton = $('confirm-cancel-btn');
  if (title) title.textContent = options.title || '确认操作';
  if (messageNode) messageNode.textContent = message;
  if (okButton) {
    okButton.textContent = options.confirmText || '确定';
    okButton.className = `btn btn-sm min-w-20 ${options.danger ? 'btn-error' : 'btn-primary'}`;
  }
  if (cancelButton) cancelButton.textContent = options.cancelText || '取消';
  confirmReturnFocus = document.activeElement;
  modal.classList.remove('hidden');
  if (options.danger) cancelButton?.focus();
  else okButton?.focus();
  return new Promise((resolve) => {
    confirmResolver = resolve;
  });
}

function onConfirmDialogKeydown(event) {
  const modal = $('confirm-modal');
  if (!modal || modal.classList.contains('hidden')) return;
  if (event.key === 'Escape') {
    event.preventDefault();
    closeConfirmDialog(false);
    return;
  }
  if (event.key === 'Tab') {
    const first = $('confirm-cancel-btn');
    const last = $('confirm-ok-btn');
    if (!first || !last) return;
    if (document.activeElement === first && event.shiftKey) {
      event.preventDefault();
      last.focus();
    } else if (document.activeElement === last && !event.shiftKey) {
      event.preventDefault();
      first.focus();
    } else if (!modal.contains(document.activeElement)) {
      event.preventDefault();
      first.focus();
    }
  }
}

function toast(message, kind = 'info') {
  const wrap = $('toast-wrap');
  if (!wrap) return;
  const item = document.createElement('div');
  const kindClass =
    kind === 'error'
      ? 'alert-error'
      : kind === 'success'
        ? 'alert-success'
        : 'alert-info';
  item.className = `pointer-events-auto alert ${kindClass} text-[12px] leading-relaxed shadow-lg`;
  item.setAttribute('role', kind === 'error' ? 'alert' : 'status');
  item.textContent = message;
  wrap.appendChild(item);
  window.setTimeout(
    () => {
      item.classList.add('opacity-0');
      item.style.transition = 'opacity 180ms ease';
      window.setTimeout(() => item.remove(), 220);
    },
    kind === 'error' ? 5200 : 3200,
  );
}

async function fetchJson(url, options = {}) {
  const method = (options.method || 'GET').toUpperCase();
  const headers = { ...(options.headers || {}) };
  if (options.body !== undefined) headers['Content-Type'] = 'application/json';
  if (method !== 'GET' && method !== 'HEAD') Object.assign(headers, API_HEADER);

  let response;
  try {
    response = await fetch(url, {
      method,
      headers,
      body: options.body,
      cache: 'no-store',
    });
  } catch {
    throw new Error('无法连接服务，请确认 ESP-Claw Hub 正在运行。');
  }

  const text = await response.text();
  let data = null;
  if (text) {
    try {
      data = JSON.parse(text);
    } catch {
      data = null;
    }
  }
  if (!response.ok) {
    let detail = text.trim() || `请求失败（HTTP ${response.status}）`;
    if (data && data.detail !== undefined) {
      detail = typeof data.detail === 'string' ? data.detail : JSON.stringify(data.detail);
    }
    throw new Error(detail);
  }
  return { response, data };
}

function setPill(state, text) {
  const pill = $('status-pill');
  const base =
    'badge badge-soft flex-1 justify-center gap-1.5 py-2.5 sm:flex-none ';
  if (state === 'ok') pill.className = base + 'badge-success';
  else if (state === 'error') pill.className = base + 'badge-error';
  else pill.className = base + 'badge-ghost';
  $('status-text').textContent = text;

  const dot = $('status-dot');
  if (state === 'ok') dot.className = 'inline-block h-2 w-2 rounded-full bg-success';
  else if (state === 'error') dot.className = 'inline-block h-2 w-2 rounded-full bg-error';
  else dot.className = 'inline-block h-2 w-2 rounded-full bg-base-content/30';
}

function applyTheme(theme, { persist = false } = {}) {
  const selected = theme === 'light' || theme === 'dark' ? theme : 'system';
  if (selected === 'system') document.documentElement.removeAttribute('data-theme');
  else document.documentElement.dataset.theme = selected;
  const select = $('theme-select');
  if (select) select.value = selected;
  if (persist) writeStorage(THEME_STORAGE_KEY, selected);
}

function initTheme() {
  applyTheme(readStorage(THEME_STORAGE_KEY) || 'system');
}

function applyCache(cache) {
  $('cache-bytes').textContent = formatBytes(cache.bytes || 0);
  $('cache-limit').textContent = `上限 ${formatBytes(cache.max_bytes || 0)} · TTL ${cache.ttl_s ?? '-'} 秒`;
  $('cache-entries').textContent = `${cache.entries ?? 0} / ${cache.segments ?? 0}`;
  $('cache-inflight').textContent = `预取中 ${cache.inflight ?? 0} 个任务`;
}

function applyAutostart(autostart) {
  const toggle = $('autostart-toggle');
  lastAutostartSupported = Boolean(autostart.supported);
  toggle.disabled = !lastAutostartSupported;
  toggle.checked = Boolean(autostart.enabled);
  $('autostart-hint').textContent = lastAutostartSupported
    ? '登录 Windows 后自动在托盘运行，不打开浏览器。'
    : '当前平台不支持开机自启（仅 Windows）。';
  $('autostart-command').textContent = autostart.command
    ? `注册表命令：${autostart.command}`
    : '';
}

function applyStatus(data) {
  lastStartedMs = data.started_ms;
  $('status-version').textContent = `v${data.version || '?'}`;
  const engineLabel = data.engine === 'mili' ? 'Mili' : 'Edge';
  setPill('ok', `运行中 · ${engineLabel}`);
  $('stat-uptime').textContent = formatUptime(data.uptime_s);
  $('stat-listen').textContent = data.listen || `0.0.0.0:${data.port}`;
  setPathValue('stat-data-dir', data.data_dir || '');
  const dbDegraded = Boolean(data.db_degraded);
  setPathValue('stat-db', data.db_path || '', dbDegraded ? '不可用' : '正常');
  const dbState = $('stat-db-state');
  if (dbState) {
    dbState.className = `badge badge-xs shrink-0 ${dbDegraded ? 'badge-warning' : 'badge-success'}`;
    dbState.textContent = dbDegraded ? '降级' : '正常';
  }
  setPathValue('stat-log', data.log_path || '', '控制台模式');
  $('degraded-banner').classList.toggle('hidden', !dbDegraded);
  $('degraded-text').textContent = dbDegraded
    ? `数据库文件 ${shortenPath(data.db_path) || '路径'} 不可用，当前设置与最近请求仅保存在内存中。`
    : '';
  $('degraded-text').title = dbDegraded ? data.db_path || '' : '';
  applyCache(data.cache || {});
  applyDiskCache(data.disk_cache || {});
  applyStorage(data.storage || {});
  applyAutostart(data.autostart || {});
}

function applyDiskCache(stats) {
  if (!stats) return;
  const summary =
    `${stats.enabled ? '已启用' : '未启用'} · ${stats.entries ?? 0} 条 · ` +
    `${formatBytes(stats.bytes || 0)} / ${formatBytes(stats.max_bytes || 0)} · ` +
    `命中 ${stats.hits ?? 0} · 未命中 ${stats.misses ?? 0}`;
  const overview = $('overview-disk-cache');
  if (overview) overview.textContent = `持久缓存：${summary}`;
  const diag = $('diag-disk-cache');
  if (diag) {
    diag.textContent =
      `持久缓存：${summary} · TTL ${Math.round((stats.ttl_s || 0) / 3600)} 小时 · ` +
      `写入 ${stats.writes ?? 0} · 淘汰 ${stats.evictions ?? 0} · 目录 ${stats.dir || '-'}`;
  }
}

function applyStorage(storage) {
  if (!storage) return;
  const serverLogBytes =
    (Number(storage.log_bytes) || 0) + (Number(storage.log_rotated_bytes) || 0);
  const deviceLogBytes =
    (Number(storage.device_log_bytes) || 0) + (Number(storage.device_log_rotated_bytes) || 0);
  const total =
    (Number(storage.db_bytes) || 0) +
    (Number(storage.wal_bytes) || 0) +
    (Number(storage.shm_bytes) || 0) +
    serverLogBytes +
    deviceLogBytes +
    (Number(storage.cache_bytes) || 0);
  const overview = $('overview-storage');
  if (overview) {
    overview.textContent =
      `存储占用：数据库 ${formatBytes((storage.db_bytes || 0) + (storage.wal_bytes || 0) + (storage.shm_bytes || 0))} · ` +
      `服务端日志 ${formatBytes(serverLogBytes)} · 设备日志 ${formatBytes(deviceLogBytes)} · ` +
      `音频缓存 ${formatBytes(storage.cache_bytes || 0)} · 合计 ${formatBytes(total)}`;
  }
  const set = (id, text) => {
    const node = $(id);
    if (node) node.textContent = text;
  };
  set('storage-db', formatBytes(storage.db_bytes || 0));
  set('storage-wal', formatBytes(storage.wal_bytes || 0));
  set('storage-shm', formatBytes(storage.shm_bytes || 0));
  set('storage-log', formatBytes(storage.log_bytes || 0));
  set('storage-log-rotated', formatBytes(storage.log_rotated_bytes || 0));
  set('storage-device-log', formatBytes(storage.device_log_bytes || 0));
  set('storage-device-log-rotated', formatBytes(storage.device_log_rotated_bytes || 0));
  set('storage-cache', `${formatBytes(storage.cache_bytes || 0)} (${storage.cache_files ?? 0} 文件)`);
}

async function loadStatus({ quiet = false } = {}) {
  const spinner = $('status-spinner');
  if (!quiet) spinner.classList.remove('hidden');
  try {
    const { data } = await fetchJson('/api/status');
    applyStatus(data);
    return data;
  } catch (error) {
    if (!shuttingDown) {
      setPill('error', '未连接');
      if (!quiet) toast(error.message, 'error');
    }
    return null;
  } finally {
    spinner.classList.add('hidden');
  }
}

function engineDefaultVoice(engine, settings = currentSettings) {
  if (engine === 'mili') {
    return (settings && settings.mili_default_voice) || 'suqing';
  }
  return (settings && settings.default_voice) || 'zh-CN-XiaoxiaoNeural';
}

function engineDefaultSpeed(engine, settings = currentSettings) {
  const fallback = SETTINGS_DEFAULTS[engine === 'mili' ? 'mili_default_speed' : 'edge_default_speed'];
  const raw =
    engine === 'mili'
      ? settings && settings.mili_default_speed
      : settings && settings.edge_default_speed;
  const value = Number(raw);
  return Number.isFinite(value) && value >= 0.5 && value <= 2 ? value : fallback;
}

function syncPreviewDefaults(settings = currentSettings) {
  const engineSelect = $('preview-engine');
  if (!engineSelect) return;
  if (!previewEngineInitialized) {
    engineSelect.value = (settings && settings.default_engine) || 'mili';
    previewEngineInitialized = true;
  }
  const speedInput = $('preview-speed');
  if (speedInput && previewSpeedAuto) {
    speedInput.value = String(engineDefaultSpeed(engineSelect.value || 'mili', settings));
  }
}

function selectDefaultVoice(value) {
  const select = $('set-default-voice');
  if (!select) return;
  const target = String(value || '').trim();
  if (!target) {
    select.value = '';
    return;
  }
  if (!Array.from(select.options).some((option) => option.value === target)) {
    const option = document.createElement('option');
    option.value = target;
    option.textContent = `${target}（当前配置）`;
    select.appendChild(option);
  }
  select.value = target;
}

function populateSettingsForm(settings) {
  $('set-default-engine').value = settings.default_engine || 'mili';
  $('set-mili-default-voice').value = settings.mili_default_voice || 'suqing';
  $('set-mili-concurrency').value = settings.mili_concurrency ?? 1;
  $('set-mili-default-speed').value = settings.mili_default_speed ?? 1;
  $('set-edge-default-speed').value = settings.edge_default_speed ?? 1;
  $('set-edge-pitch-hz').value = settings.edge_pitch_hz ?? 0;
  $('set-edge-volume-percent').value = settings.edge_volume_percent ?? 0;
  selectDefaultVoice(settings.default_voice || '');
  $('set-default-max-chars').value = settings.default_max_chars ?? 300;
  $('set-default-summary-strategy').value = settings.default_summary_strategy || 'truncate';
  $('set-default-response-format').value = settings.default_response_format || 'wav';
  $('set-first-segment-chars').value = settings.first_segment_chars ?? 30;
  $('set-segment-chars').value = settings.segment_chars ?? 55;
  $('set-edge-concurrency').value = settings.edge_concurrency ?? 3;
  $('set-cache-ttl-s').value = settings.cache_ttl_s ?? 120;
  $('set-cache-max-mib').value = Math.max(
    1,
    Math.round((Number(settings.cache_max_bytes) || 0) / 1048576),
  );
  $('set-requests-max-count').value = settings.requests_max_count ?? 100;
  $('set-requests-max-mib').value = Math.max(
    8,
    Math.round((Number(settings.requests_max_bytes) || 0) / 1048576),
  );
  $('set-persistent-cache-enabled').checked = Boolean(settings.persistent_cache_enabled);
  $('set-persistent-cache-ttl-h').value = Math.max(
    1,
    Math.round((Number(settings.persistent_cache_ttl_s) || 0) / 3600),
  );
  $('set-persistent-cache-max-mib').value = Math.max(
    1,
    Math.round((Number(settings.persistent_cache_max_bytes) || 0) / 1048576),
  );
}

function populateCodingForm(source) {
  const enabled =
    source.coding_enabled !== undefined ? source.coding_enabled : source.enabled;
  const url =
    source.coding_opencode_url !== undefined ? source.coding_opencode_url : source.opencode_url;
  const projectDir =
    source.coding_project_dir !== undefined ? source.coding_project_dir : source.project_dir;
  $('set-coding-enabled').checked = Boolean(enabled);
  $('set-coding-url').value = url || 'http://127.0.0.1:4096';
  $('set-coding-project-dir').value = projectDir || '';
}

function settingsFormSnapshot() {
  return JSON.stringify({
    default_engine: $('set-default-engine').value,
    default_voice: $('set-default-voice').value.trim(),
    mili_default_voice: $('set-mili-default-voice').value,
    mili_concurrency: $('set-mili-concurrency').value.trim(),
    mili_default_speed: $('set-mili-default-speed').value.trim(),
    edge_default_speed: $('set-edge-default-speed').value.trim(),
    edge_pitch_hz: $('set-edge-pitch-hz').value.trim(),
    edge_volume_percent: $('set-edge-volume-percent').value.trim(),
    default_max_chars: $('set-default-max-chars').value.trim(),
    default_summary_strategy: $('set-default-summary-strategy').value,
    default_response_format: $('set-default-response-format').value,
    first_segment_chars: $('set-first-segment-chars').value.trim(),
    segment_chars: $('set-segment-chars').value.trim(),
    edge_concurrency: $('set-edge-concurrency').value.trim(),
    cache_ttl_s: $('set-cache-ttl-s').value.trim(),
    cache_max_mib: $('set-cache-max-mib').value.trim(),
    requests_max_count: $('set-requests-max-count').value.trim(),
    requests_max_mib: $('set-requests-max-mib').value.trim(),
    persistent_cache_enabled: Boolean($('set-persistent-cache-enabled').checked),
    persistent_cache_ttl_h: $('set-persistent-cache-ttl-h').value.trim(),
    persistent_cache_max_mib: $('set-persistent-cache-max-mib').value.trim(),
  });
}

function codingFormSnapshot() {
  return JSON.stringify({
    coding_enabled: Boolean($('set-coding-enabled').checked),
    coding_opencode_url: $('set-coding-url').value.trim(),
    coding_project_dir: $('set-coding-project-dir').value.trim(),
  });
}

function updateSettingsDirty() {
  const badge = $('settings-dirty-badge');
  if (!settingsBaseline) {
    if (badge) badge.classList.add('hidden');
    return;
  }
  settingsDirty = settingsFormSnapshot() !== settingsBaseline;
  if (badge) badge.classList.toggle('hidden', !settingsDirty);
}

function updateCodingDirty() {
  const badge = $('coding-dirty-badge');
  if (!codingBaseline) {
    if (badge) badge.classList.add('hidden');
    return;
  }
  codingDirty = codingFormSnapshot() !== codingBaseline;
  if (badge) badge.classList.toggle('hidden', !codingDirty);
}

function validateSettingsLinkage() {
  const firstRaw = $('set-first-segment-chars').value.trim();
  const segmentRaw = $('set-segment-chars').value.trim();
  const first = Number(firstRaw);
  const segment = Number(segmentRaw);
  const invalid =
    firstRaw !== '' &&
    segmentRaw !== '' &&
    Number.isFinite(first) &&
    Number.isFinite(segment) &&
    first > segment;
  const firstInput = $('set-first-segment-chars');
  const segmentInput = $('set-segment-chars');
  const hint = $('settings-validation-hint');
  const message = invalid ? '首段字符数不能大于普通分段字符数。' : '';
  firstInput.setCustomValidity(message);
  firstInput.classList.toggle('input-error', invalid);
  segmentInput.classList.toggle('input-error', invalid);
  if (hint) {
    hint.textContent = message;
    hint.classList.toggle('hidden', !invalid);
  }
  return !invalid;
}

function validateCodingForm() {
  const urlInput = $('set-coding-url');
  const hint = $('coding-validation-hint');
  const message = urlInput.value.trim() === '' ? 'OpenCode 地址不能为空。' : '';
  urlInput.classList.toggle('input-error', Boolean(message));
  if (hint) {
    hint.textContent = message;
    hint.classList.toggle('hidden', !message);
  }
  return !message;
}

function markSettingsClean() {
  settingsBaseline = settingsFormSnapshot();
  settingsDirty = false;
  const badge = $('settings-dirty-badge');
  if (badge) badge.classList.add('hidden');
}

function markCodingClean() {
  codingBaseline = codingFormSnapshot();
  codingDirty = false;
  const badge = $('coding-dirty-badge');
  if (badge) badge.classList.add('hidden');
  renderCodingConfigs();
}

function applySettings(settings, { resetGeneral = true, resetCoding = true } = {}) {
  currentSettings = settings;
  if (resetGeneral) {
    populateSettingsForm(settings);
    validateSettingsLinkage();
    markSettingsClean();
  }
  if (resetCoding) {
    populateCodingForm(settings);
    validateCodingForm();
    markCodingClean();
  }
  syncPreviewDefaults(settings);
}

function onSettingsFormChange() {
  validateSettingsLinkage();
  updateSettingsDirty();
}

function onCodingFormChange() {
  validateCodingForm();
  updateCodingDirty();
}

async function resetSettingsDefaults() {
  if (
    settingsDirty &&
    !(await confirmAction('将运行参数表单恢复为默认值（尚未保存），确定继续？', {
      title: '恢复默认参数',
      confirmText: '恢复默认',
      danger: true,
    }))
  ) {
    return;
  }
  populateSettingsForm(SETTINGS_DEFAULTS);
  validateSettingsLinkage();
  updateSettingsDirty();
  toast('已填入默认值，点击“保存参数”后生效', 'info');
}

async function resetCodingDefaults() {
  if (
    codingDirty &&
    !(await confirmAction('将开发监控表单恢复为默认值（尚未保存），确定继续？', {
      title: '恢复默认开发监控配置',
      confirmText: '恢复默认',
      danger: true,
    }))
  ) {
    return;
  }
  populateCodingForm(SETTINGS_DEFAULTS);
  validateCodingForm();
  updateCodingDirty();
  toast('已填入默认值，点击“保存配置”后生效', 'info');
}

async function loadSettings(showError = true, options = {}) {
  try {
    const { data } = await fetchJson('/api/settings');
    applySettings(data, options);
    return data;
  } catch (error) {
    if (showError) toast(error.message, 'error');
    return null;
  }
}

function readInteger(id, label, min, max) {
  const raw = $(id).value.trim();
  const value = Number(raw);
  if (!Number.isInteger(value) || value < min || value > max) {
    throw new Error(`${label} 必须是 ${min}–${max} 的整数`);
  }
  return value;
}

function readNumber(id, label, min, max) {
  const raw = $(id).value.trim();
  const value = Number(raw);
  if (raw === '' || !Number.isFinite(value) || value < min || value > max) {
    throw new Error(`${label} 必须是 ${min}–${max} 的数字`);
  }
  return value;
}

async function saveSettings(event) {
  if (event) event.preventDefault();
  let payload;
  try {
    payload = {
      default_engine: $('set-default-engine').value,
      default_voice: $('set-default-voice').value.trim(),
      mili_default_voice: $('set-mili-default-voice').value,
      mili_concurrency: readInteger('set-mili-concurrency', 'Mili 并发上限', 1, 8),
      mili_default_speed: readNumber('set-mili-default-speed', 'Mili 默认语速', 0.5, 2),
      edge_default_speed: readNumber('set-edge-default-speed', 'Edge 默认语速', 0.5, 2),
      edge_pitch_hz: readInteger('set-edge-pitch-hz', 'Edge 默认音高', -100, 100),
      edge_volume_percent: readInteger('set-edge-volume-percent', 'Edge 默认音量', -100, 100),
      default_max_chars: readInteger('set-default-max-chars', '默认最大字符数', 20, 2000),
      default_summary_strategy: $('set-default-summary-strategy').value,
      default_response_format: $('set-default-response-format').value,
      first_segment_chars: readInteger('set-first-segment-chars', '首段字符数', 10, 300),
      segment_chars: readInteger('set-segment-chars', '普通分段字符数', 20, 300),
      edge_concurrency: readInteger('set-edge-concurrency', 'Edge 并发上限', 1, 8),
      cache_ttl_s: readInteger('set-cache-ttl-s', '分段缓存 TTL', 5, 3600),
      cache_max_mib: Number($('set-cache-max-mib').value),
      requests_max_count: readInteger('set-requests-max-count', '最近请求保留条数', 10, 10000),
      requests_max_mib: Number($('set-requests-max-mib').value),
      persistent_cache_enabled: Boolean($('set-persistent-cache-enabled').checked),
      persistent_cache_ttl_h: readInteger('set-persistent-cache-ttl-h', '持久缓存 TTL', 1, 8760),
      persistent_cache_max_mib: Number($('set-persistent-cache-max-mib').value),
    };
    if (!Number.isFinite(payload.cache_max_mib) || payload.cache_max_mib < 1 || payload.cache_max_mib > 512) {
      throw new Error('分段缓存上限必须是 1–512 MiB');
    }
    payload.cache_max_bytes = Math.round(payload.cache_max_mib * 1048576);
    delete payload.cache_max_mib;
    if (!Number.isFinite(payload.requests_max_mib) || payload.requests_max_mib < 8 || payload.requests_max_mib > 4096) {
      throw new Error('最近请求容量上限必须是 8–4096 MiB');
    }
    payload.requests_max_bytes = Math.round(payload.requests_max_mib * 1048576);
    delete payload.requests_max_mib;
    payload.persistent_cache_ttl_s = payload.persistent_cache_ttl_h * 3600;
    delete payload.persistent_cache_ttl_h;
    if (
      !Number.isFinite(payload.persistent_cache_max_mib) ||
      payload.persistent_cache_max_mib < 1 ||
      payload.persistent_cache_max_mib > 16384
    ) {
      throw new Error('持久缓存上限必须是 1–16384 MiB');
    }
    payload.persistent_cache_max_bytes = Math.round(payload.persistent_cache_max_mib * 1048576);
    delete payload.persistent_cache_max_mib;
    if (payload.first_segment_chars > payload.segment_chars) {
      throw new Error('首段字符数不能大于普通分段字符数');
    }
    if (!payload.default_voice) {
      throw new Error('默认音色不能为空');
    }
    if (!['mili', 'edge'].includes(payload.default_engine)) {
      throw new Error('默认引擎必须是 mili 或 edge');
    }
    if (!['suqing', 'linxi', 'luchuan'].includes(payload.mili_default_voice)) {
      throw new Error('Mili 默认音色必须是 suqing、linxi 或 luchuan');
    }
    if (!['truncate', 'head_tail', 'first_key', 'items', 'auto'].includes(payload.default_summary_strategy)) {
      throw new Error('默认摘要策略无效');
    }
    if (!['wav', 'mp3'].includes(payload.default_response_format)) {
      throw new Error('默认输出格式必须是 wav 或 mp3');
    }
  } catch (error) {
    toast(error.message, 'error');
    return;
  }

  const button = $('save-settings-btn');
  const original = button.textContent;
  button.disabled = true;
  button.textContent = '保存中…';
  try {
    const { data } = await fetchJson('/api/settings', {
      method: 'POST',
      body: JSON.stringify(payload),
    });
    applySettings(data, { resetCoding: false });
    const previewEngine = $('preview-engine');
    if (previewEngine && (previewEngine.value === '' || !previewEngineInitialized)) {
      previewEngine.value = data.default_engine || 'mili';
      previewEngineInitialized = true;
    }
    const previewEngineName = previewEngine?.value || data.default_engine || 'mili';
    const select = $('preview-voice');
    const defaultVoice = engineDefaultVoice(previewEngineName, data);
    if (Array.from(select.options).some((option) => option.value === defaultVoice)) {
      select.value = defaultVoice;
    }
    toast('运行参数已保存并立即生效', 'success');
    loadStatus({ quiet: true });
  } catch (error) {
    toast(error.message, 'error');
  } finally {
    button.disabled = false;
    button.textContent = original;
  }
}

const CODING_CONFIG_HINT = '“正在监控”中的项目会参与采集并推送到设备，最多同时监控 16 个；点击卡片上的 ←/→ 可在“正在监控”和“历史记录”间移动。仅保存启用开关、OpenCode 地址与项目目录，最多 50 个。';
let editingCodingConfigId = null;

function codingFormPayload() {
  return {
    coding_enabled: Boolean($('set-coding-enabled').checked),
    coding_opencode_url: $('set-coding-url').value.trim(),
    coding_project_dir: $('set-coding-project-dir').value.trim(),
  };
}

async function saveCodingSettings(event) {
  if (event) event.preventDefault();
  if (!validateCodingForm()) {
    toast('请检查开发监控配置', 'error');
    return;
  }
  const button = $('save-coding-btn');
  const original = button.textContent;
  button.disabled = true;
  button.textContent = '保存中…';
  try {
    const { data } = await fetchJson('/api/settings', {
      method: 'POST',
      body: JSON.stringify(codingFormPayload()),
    });
    applySettings(data, { resetGeneral: false, resetCoding: true });
    toast('开发监控配置已保存并立即生效', 'success');
    loadStatus({ quiet: true });
    if (!$('coding-status-view').classList.contains('hidden')) loadCodingStatus();
  } catch (error) {
    toast(error.message, 'error');
  } finally {
    button.disabled = false;
    button.textContent = original;
  }
}

function resetCodingConfigEditing() {
  editingCodingConfigId = null;
  $('coding-config-name').value = '';
  $('coding-config-save-btn').textContent = '将当前表单保存为配置';
  $('coding-config-cancel-edit-btn').classList.add('hidden');
  $('coding-config-hint').textContent = CODING_CONFIG_HINT;
}

function setCodingConfigEditing(config) {
  editingCodingConfigId = config.id;
  $('coding-config-name').value = config.name || '';
  $('coding-config-save-btn').textContent = '更新所选配置';
  $('coding-config-cancel-edit-btn').classList.remove('hidden');
  $('coding-config-hint').textContent = `正在编辑配置“${config.name || '未命名'}”；修改上方表单后点击“更新所选配置”。`;
  populateCodingForm(config);
  validateCodingForm();
  updateCodingDirty();
  $('coding-form').scrollIntoView({ behavior: 'smooth', block: 'start' });
  $('coding-config-name').focus();
}

function applyCodingConfigsPayload(data) {
  if (!data || typeof data !== 'object') return;
  codingConfigs = Array.isArray(data.configs) ? data.configs : [];
  codingConfigsMax = Number(data.max_configs) || codingConfigsMax;
  codingConfigsMaxMonitored = Number(data.max_monitored) || codingConfigsMaxMonitored;
  renderCodingConfigs();
}

function createEmptyCodingSection(text) {
  const empty = document.createElement('div');
  empty.className =
    'rounded-field border border-dashed border-base-300 px-3 py-3 text-center text-[11px] leading-relaxed text-base-content/45';
  empty.textContent = text;
  return empty;
}

function renderCodingConfigCard(config, monitored) {
  const row = document.createElement('div');
  row.className = 'rounded-field border border-base-300 bg-base-100/60 px-3 py-2.5';

  const header = document.createElement('div');
  header.className = 'flex flex-wrap items-center gap-1.5';
  const name = document.createElement('span');
  name.className = 'break-words text-[12px] font-semibold';
  name.textContent = config.name || '未命名';
  header.appendChild(name);
  row.appendChild(header);

  const meta = document.createElement('div');
  meta.className = 'mt-1 grid grid-cols-1 gap-0.5 text-[11px] leading-relaxed text-base-content/60';
  const dir = document.createElement('div');
  dir.className = 'break-all font-mono text-[11px] text-base-content/75';
  dir.textContent = config.project_dir || '—';
  dir.title = config.project_dir || '';
  meta.appendChild(dir);
  const detail = document.createElement('div');
  detail.className = 'break-all';
  const updated = config.updated_at ? new Date(config.updated_at).toLocaleString() : '—';
  detail.textContent = `${config.opencode_url || '-'} · 更新于 ${updated}`;
  meta.appendChild(detail);
  row.appendChild(meta);

  const actions = document.createElement('div');
  actions.className = 'mt-2 flex flex-wrap items-center gap-1.5';
  const moveButton = document.createElement('button');
  moveButton.type = 'button';
  moveButton.className = 'btn btn-ghost btn-xs';
  moveButton.textContent = monitored ? '←' : '→';
  moveButton.title = monitored ? '移入历史记录' : '移入正在监控';
  moveButton.setAttribute('aria-label', monitored ? '移入历史记录' : '移入正在监控');
  moveButton.addEventListener('click', () => moveCodingConfig(config, !monitored));
  actions.appendChild(moveButton);

  const editButton = document.createElement('button');
  editButton.type = 'button';
  editButton.className = 'btn btn-ghost btn-xs';
  editButton.textContent = '编辑';
  editButton.addEventListener('click', () => setCodingConfigEditing(config));
  actions.appendChild(editButton);

  const deleteButton = document.createElement('button');
  deleteButton.type = 'button';
  deleteButton.className = 'btn btn-ghost btn-xs text-error';
  deleteButton.textContent = '删除';
  deleteButton.addEventListener('click', () => deleteCodingConfig(config));
  actions.appendChild(deleteButton);

  row.appendChild(actions);
  return row;
}

function renderCodingConfigs() {
  const monitoredList = $('coding-monitored-list');
  const historyList = $('coding-history-list');
  if (!monitoredList || !historyList) return;
  const monitored = codingConfigs.filter((config) => Boolean(config.monitored));
  const history = codingConfigs.filter((config) => !config.monitored);
  const countBadge = $('coding-monitored-count');
  if (countBadge) {
    countBadge.textContent = `${monitored.length}/${codingConfigsMaxMonitored}`;
    countBadge.className = `badge badge-sm ${
      monitored.length >= codingConfigsMaxMonitored ? 'badge-warning' : 'badge-ghost'
    }`;
  }
  const historyBadge = $('coding-history-count');
  if (historyBadge) historyBadge.textContent = `${history.length}`;

  monitoredList.replaceChildren();
  if (!codingConfigs.length) {
    monitoredList.appendChild(
      createEmptyCodingSection('还没有保存的命名配置。填写上方当前配置和名称后点击“将当前表单保存为配置”。'),
    );
  } else if (!monitored.length) {
    monitoredList.appendChild(
      createEmptyCodingSection('暂无正在监控的项目，可从左侧历史记录点击 → 移入。'),
    );
  } else {
    for (const config of monitored) {
      monitoredList.appendChild(renderCodingConfigCard(config, true));
    }
  }

  historyList.replaceChildren();
  if (!history.length) {
    historyList.appendChild(
      createEmptyCodingSection(
        codingConfigs.length
          ? '暂无历史记录，可从右侧正在监控点击 ← 移入。'
          : '暂无历史记录。',
      ),
    );
  } else {
    for (const config of history) {
      historyList.appendChild(renderCodingConfigCard(config, false));
    }
  }
}

async function loadCodingConfigs(showError = true) {
  try {
    const { data } = await fetchJson('/api/coding/configs');
    applyCodingConfigsPayload(data);
    return data;
  } catch (error) {
    if (showError) toast(error.message, 'error');
    return null;
  }
}

async function moveCodingConfig(config, monitored) {
  if (monitored) {
    const monitoredCount = codingConfigs.filter((item) => Boolean(item.monitored)).length;
    if (monitoredCount >= codingConfigsMaxMonitored) {
      toast(`最多同时监控 ${codingConfigsMaxMonitored} 个项目，请先将其他项目移入历史记录`, 'error');
      return;
    }
  }
  try {
    const { data } = await fetchJson(`/api/coding/configs/${encodeURIComponent(config.id)}/monitor`, {
      method: 'POST',
      body: JSON.stringify({ monitored }),
    });
    applyCodingConfigsPayload(data);
    toast(
      monitored ? `已将“${config.name}”移入正在监控` : `已将“${config.name}”移入历史记录`,
      'success',
    );
    if (!$('coding-status-view').classList.contains('hidden')) loadCodingStatus();
  } catch (error) {
    toast(error.message, 'error');
    if (monitored) loadCodingConfigs(false);
  }
}

async function saveCodingConfig() {
  const name = $('coding-config-name').value.trim();
  if (!name) {
    toast('请填写配置名称', 'error');
    $('coding-config-name').focus();
    return;
  }
  if (!validateCodingForm()) {
    toast('请检查开发监控配置', 'error');
    return;
  }
  const button = $('coding-config-save-btn');
  button.disabled = true;
  button.textContent = '保存中…';
  const editingId = editingCodingConfigId;
  try {
    const { data } = await fetchJson('/api/coding/configs', {
      method: 'POST',
      body: JSON.stringify({
        id: editingId || 0,
        name,
        enabled: Boolean($('set-coding-enabled').checked),
        opencode_url: $('set-coding-url').value.trim(),
        project_dir: $('set-coding-project-dir').value.trim(),
      }),
    });
    applyCodingConfigsPayload(data);
    resetCodingConfigEditing();
    toast(editingId ? '命名配置已更新' : '命名配置已保存', 'success');
  } catch (error) {
    toast(error.message, 'error');
  } finally {
    button.disabled = false;
    button.textContent = editingCodingConfigId ? '更新所选配置' : '将当前表单保存为配置';
  }
}

async function deleteCodingConfig(config) {
  if (
    !(await confirmAction(`删除命名配置“${config.name}”？当前运行参数不会改变。`, {
      title: '删除开发监控配置',
      confirmText: '删除',
      danger: true,
    }))
  ) {
    return;
  }
  try {
    const { data } = await fetchJson(`/api/coding/configs/${encodeURIComponent(config.id)}`, {
      method: 'DELETE',
    });
    applyCodingConfigsPayload(data);
    if (editingCodingConfigId === config.id) resetCodingConfigEditing();
    toast('命名配置已删除', 'success');
  } catch (error) {
    toast(error.message, 'error');
  }
}

async function testCodingConnection() {
  const button = $('coding-test-btn');
  const view = $('coding-test-result');
  const url = $('set-coding-url').value.trim();
  const projectDir = $('set-coding-project-dir').value.trim();
  button.disabled = true;
  const original = button.textContent;
  button.textContent = '测试中…';
  try {
    const { data } = await fetchJson('/api/coding/test', {
      method: 'POST',
      body: JSON.stringify({ opencode_url: url, project_dir: projectDir }),
    });
    view.textContent = `${data.message || '连接成功'} · OpenCode ${data.opencode_version || '-'}${data.auth_configured ? ' · 已配置认证' : ' · 未配置认证'}`;
    view.className = 'rounded-field border border-success/30 bg-success/10 px-3 py-2 text-[11px] leading-relaxed sm:col-span-2';
    toast('OpenCode 连接测试成功', 'success');
  } catch (error) {
    view.textContent = `连接测试失败：${error.message}`;
    view.className = 'rounded-field border border-error/30 bg-error/10 px-3 py-2 text-[11px] leading-relaxed sm:col-span-2';
    toast(error.message, 'error');
  } finally {
    button.disabled = false;
    button.textContent = original;
  }
}

async function loadCodingStatus() {
  const view = $('coding-status-view');
  try {
    const { data } = await fetchJson('/v1/coding/status');
    const monitor = data.monitor || {};
    const project = data.project || {};
    const session = data.session || {};
    const permission = data.permission || {};
    const updated = monitor.updated_at_ms
      ? new Date(monitor.updated_at_ms).toLocaleString()
      : '—';
    const permissionText = permission.pending
      ? `${permission.count} 项 · ${permission.action || ''} ${(permission.resources || []).join(' ')} ${permission.message || ''}`.trim()
      : '无';
    const lines = [
      `监控状态：${monitor.state || '-'}${monitor.stale ? '（已过期）' : ''} · 启用：${data.enabled ? '是' : '否'}`,
      `OpenCode：${monitor.opencode_version || '-'} · ${monitor.opencode_url || '-'}`,
      `最近更新：${updated}${monitor.last_error ? ` · 最近错误：${monitor.last_error}` : ''}`,
      `项目：${project.name || '-'} · 分支 ${project.branch || '-'} · 改动 ${project.changed_files ?? 0} 个文件 (+${project.additions ?? 0}/-${project.deletions ?? 0})`,
      `会话：${session.status_label || session.status || '无活动'}${session.title ? ` · ${session.title}` : ''} · 工作模式 ${session.agent || '-'}${session.current_tool ? ` · 工具 ${session.current_tool}${session.current_file ? ` (${session.current_file})` : ''}` : ''}`,
      session.progress
        ? `进展：${session.progress}`
        : session.user_input
          ? `输入：${session.user_input}`
          : '进展：—',
      `待确认权限：${permissionText}`,
    ];
    view.textContent = lines.join('\n');
    view.classList.remove('hidden');
  } catch (error) {
    view.textContent = `读取监控状态失败：${error.message}`;
    view.classList.remove('hidden');
    toast(error.message, 'error');
  }
}

function renderVoices(fallbackVoice, failed = false, engine = 'mili') {
  const select = $('preview-voice');
  const previous = select.value;
  select.replaceChildren();

  const defaultVoice = fallbackVoice || engineDefaultVoice(engine);
  let list = voices;
  if (list.length === 0) {
    list = [
      {
        ShortName: defaultVoice,
        Locale: '',
        Gender: '',
        FriendlyName: '',
      },
    ];
  }
  for (const voice of list) {
    const shortName = voice.ShortName || voice.short_name || '';
    if (!shortName) continue;
    const locale = voice.Locale || voice.locale || '';
    const gender = voice.Gender || voice.gender || '';
    const friendly = voice.FriendlyName || voice.friendly_name || '';

    const option = document.createElement('option');
    option.value = shortName;
    option.textContent = `${shortName} · ${locale}${gender ? ' · ' + gender : ''}${friendly ? ' · ' + friendly : ''}`;
    select.appendChild(option);
  }

  const options = Array.from(select.options);
  if (previous && options.some((option) => option.value === previous)) {
    select.value = previous;
  } else if (defaultVoice && options.some((option) => option.value === defaultVoice)) {
    select.value = defaultVoice;
  }
  $('voice-count').textContent = failed
    ? '音色列表加载失败，暂用默认音色'
    : `共 ${voices.length} 个音色`;
}

async function loadVoices(showError = false) {
  const engine = $('preview-engine')?.value || 'mili';
  try {
    const { data } = await fetchJson(`/api/voices?engine=${encodeURIComponent(engine)}`, {
      method: 'GET',
    });
    voices = Array.isArray(data.voices) ? data.voices : [];
    renderVoices(data.default_voice || engineDefaultVoice(engine), false, engine);
    return true;
  } catch (error) {
    voices = [];
    renderVoices(engineDefaultVoice(engine), true, engine);
    if (showError) toast(error.message, 'error');
    return false;
  }
}

function renderDefaultVoiceOptions(list, fallbackVoice, failed = false) {
  const select = $('set-default-voice');
  if (!select) return;
  const previous =
    select.value ||
    (currentSettings && currentSettings.default_voice) ||
    fallbackVoice ||
    'zh-CN-XiaoxiaoNeural';
  select.replaceChildren();
  const seen = new Set();
  for (const voice of Array.isArray(list) ? list : []) {
    const shortName = String(voice.ShortName || voice.short_name || '').trim();
    if (!shortName || seen.has(shortName)) continue;
    seen.add(shortName);
    const locale = voice.Locale || voice.locale || '';
    const gender = voice.Gender || voice.gender || '';
    const friendly = voice.FriendlyName || voice.friendly_name || '';
    const option = document.createElement('option');
    option.value = shortName;
    option.textContent = `${shortName} · ${locale}${gender ? ' · ' + gender : ''}${friendly ? ' · ' + friendly : ''}`;
    select.appendChild(option);
  }
  selectDefaultVoice(previous);
  const hint = $('set-default-voice-hint');
  if (hint) {
    hint.textContent = failed
      ? 'Edge 音色列表加载失败，已保留当前配置；可在试听页点击“刷新音色列表”重试。'
      : '从 Edge 音色列表选择；旧别名 zf_001 / zh_CN-huayan-medium 会自动指向当前引擎的默认音色。';
  }
}

async function loadDefaultVoiceOptions(showError = false) {
  try {
    const { data } = await fetchJson('/api/voices?engine=edge', { method: 'GET' });
    renderDefaultVoiceOptions(
      data.voices,
      data.default_voice || engineDefaultVoice('edge'),
      false,
    );
    return true;
  } catch (error) {
    const select = $('set-default-voice');
    const fallback =
      (currentSettings && currentSettings.default_voice) || engineDefaultVoice('edge');
    if (!select || select.options.length <= 1) {
      renderDefaultVoiceOptions([], fallback, true);
    } else {
      const hint = $('set-default-voice-hint');
      if (hint) {
        hint.textContent = 'Edge 音色列表刷新失败，已保留当前列表；请检查网络后重试。';
      }
    }
    if (showError) toast(error.message, 'error');
    return false;
  }
}

function addCell(row, text, className = '') {
  const cell = document.createElement('td');
  cell.className = className;
  cell.textContent = text;
  row.appendChild(cell);
  return cell;
}

function addTextCell(row, text, maxWidthClass = 'max-w-[220px]') {
  const value = typeof text === 'string' ? text : '';
  const cell = document.createElement('td');
  const wrap = document.createElement('div');
  wrap.className = `${maxWidthClass} truncate text-[11px] ${value ? '' : 'text-base-content/30'}`;
  wrap.textContent = value || '—';
  wrap.title = value;
  cell.appendChild(wrap);
  row.appendChild(cell);
  return wrap;
}

function addSentenceCell(row, text) {
  const value = typeof text === 'string' ? text : '';
  const cell = document.createElement('td');
  cell.className = 'align-top';
  const wrap = document.createElement('div');
  wrap.className = `min-w-[260px] max-w-[460px] whitespace-pre-wrap break-words text-[11px] leading-relaxed ${
    value ? 'text-base-content/90' : 'text-base-content/30'
  }`;
  wrap.textContent = value || '—';
  if (value) wrap.title = value;
  cell.appendChild(wrap);
  row.appendChild(cell);
  return wrap;
}

function requestSentence(item) {
  if (!item) return '';
  return typeof item.synth_text === 'string' ? item.synth_text : '';
}

function requestCharCount(text) {
  return Array.from(String(text || '')).length;
}

function requestFormat(item) {
  return (
    String(item.format || 'bin')
      .toLowerCase()
      .replace(/[^a-z0-9]/g, '') || 'bin'
  );
}

function requestIsSegmented(item) {
  if (!item) return false;
  if (Number(item.segment_count || 0) > 0) return true;
  const members = Array.isArray(item.members) ? item.members : [];
  return members.some((member) => member.segment_index != null);
}

function requestIds(item) {
  if (!item) return [];
  if (Array.isArray(item.segment_ids) && item.segment_ids.length > 0) {
    return item.segment_ids.map(Number).filter(Number.isFinite);
  }
  if (Array.isArray(item.members) && item.members.length > 0) {
    return item.members
      .map((member) => Number(member.id))
      .filter(Number.isFinite);
  }
  const id = Number(item.id);
  return Number.isFinite(id) ? [id] : [];
}

function requestIdLabel(item) {
  const ids = requestIds(item).sort((left, right) => left - right);
  if (ids.length <= 1) return `#${item?.id ?? (ids[0] ?? '-')}`;
  return `#${ids[0]}–#${ids[ids.length - 1]}`;
}

function requestSegmentProgress(item) {
  const count = Number(item?.segment_count || 0);
  if (count <= 0) return '';
  const successful = Number(item?.successful_segments ?? 0);
  return `${successful}/${count} 段`;
}

function finalAttemptFor(attempts) {
  if (!Array.isArray(attempts) || attempts.length === 0) return null;
  const ok = attempts.filter(
    (entry) => Number(entry.status) >= 200 && Number(entry.status) < 300,
  );
  return ok.length > 0 ? ok[ok.length - 1] : attempts[attempts.length - 1];
}

function requestStatusBadge(item, size = 'badge-xs') {
  const badge = document.createElement('span');
  const ok = Number(item.status) >= 200 && Number(item.status) < 300;
  badge.className = `badge ${size} ${ok ? 'badge-success' : 'badge-error'}`;
  badge.textContent = String(item.status ?? '-');
  return badge;
}

function requestCheckbox(item) {
  const box = document.createElement('input');
  box.type = 'checkbox';
  box.className = 'checkbox checkbox-xs';
  const id = String(item.id);
  box.checked = selectedRequestIds.has(id);
  box.title = `选择请求 ${requestIdLabel(item)}`;
  box.setAttribute('aria-label', box.title);
  box.addEventListener('change', () => {
    if (box.checked) selectedRequestIds.add(id);
    else selectedRequestIds.delete(id);
    updateRequestSelectionUi();
  });
  return box;
}

function updateRequestSelectionUi() {
  const count = selectedRequestIds.size;
  const countNode = $('req-selected-count');
  if (countNode) countNode.textContent = `已选 ${count} 条`;
  const deleteBtn = $('req-delete-selected-btn');
  if (deleteBtn) deleteBtn.disabled = count === 0;
  const selectAll = $('req-select-all');
  if (selectAll) {
    const ids = requestItems.map((item) => String(item.id));
    const selectedOnPage = ids.filter((id) => selectedRequestIds.has(id)).length;
    selectAll.checked = ids.length > 0 && selectedOnPage === ids.length;
    selectAll.indeterminate = selectedOnPage > 0 && selectedOnPage < ids.length;
    selectAll.disabled = ids.length === 0;
  }
}

function buildRequestAudio(item, { mobile = false, group = true } = {}) {
  const audioId = Number(item.id);
  const src = group
    ? `/api/requests/group/${audioId}/audio`
    : `/api/requests/${audioId}/audio`;
  const wrap = document.createElement('div');
  wrap.className = mobile
    ? 'flex flex-col gap-2 sm:flex-row sm:items-center'
    : 'flex min-w-[220px] items-center gap-1.5';

  const audio = document.createElement('audio');
  audio.controls = true;
  audio.preload = 'none';
  audio.className = mobile ? 'w-full min-w-0 sm:flex-1' : 'w-44';
  audio.src = src;
  audio.dataset.audioKey = group ? `group:${audioId}` : `member:${audioId}`;
  audio.title = group
    ? `请求 ${requestIdLabel(item)} 的合并 TTS 音频`
    : `请求 #${audioId} 的 TTS 音频`;

  const format = requestFormat(item);
  const download = document.createElement('a');
  download.href = src;
  download.download = `${group && requestIds(item).length > 1 ? 'tts-group' : 'tts'}-${audioId}.${format}`;
  download.className = mobile ? 'btn btn-sm w-full sm:w-auto' : 'btn btn-ghost btn-xs';
  download.textContent = '下载';
  download.title = '下载 TTS 音频文件';

  wrap.append(audio, download);
  return wrap;
}

function buildRequestMemberAudio(member, format) {
  const id = Number(member.id);
  const src = `/api/requests/${id}/audio`;
  const extension = String(format || 'bin')
    .toLowerCase()
    .replace(/[^a-z0-9]/g, '') || 'bin';
  const wrap = document.createElement('div');
  wrap.className = 'flex min-w-0 flex-1 flex-col gap-1 sm:flex-row sm:items-center';

  const audio = document.createElement('audio');
  audio.controls = true;
  audio.preload = 'none';
  audio.className = 'h-9 w-full min-w-0 sm:flex-1';
  audio.src = src;
  audio.dataset.audioKey = `member:${id}`;
  audio.title = `分段记录 #${id} 的 TTS 音频`;

  const download = document.createElement('a');
  download.href = src;
  download.download = `tts-${id}.${extension}`;
  download.className = 'btn btn-ghost btn-xs w-full sm:w-auto';
  download.textContent = '下载';
  download.title = '下载该分段的 TTS 音频文件';

  wrap.append(audio, download);
  return wrap;
}

function addAudioCell(row, item) {
  const cell = document.createElement('td');
  if (!item.has_full_audio) {
    const empty = document.createElement('span');
    empty.className = 'text-[11px] text-base-content/30';
    empty.textContent = item.has_audio ? '音频不完整' : '—';
    if (item.has_audio) empty.title = '请在展开分段或详情中试听各分段音频';
    cell.appendChild(empty);
    row.appendChild(cell);
    return cell;
  }
  cell.appendChild(buildRequestAudio(item));
  row.appendChild(cell);
  return cell;
}

function requestMetaItem(label, value) {
  const wrap = document.createElement('div');
  wrap.className = 'min-w-0';
  const dt = document.createElement('dt');
  dt.className = 'text-[10.5px] text-base-content/45';
  dt.textContent = label;
  const dd = document.createElement('dd');
  dd.className = 'mt-0.5 break-words font-mono text-[11px] text-base-content/80';
  dd.textContent = value;
  wrap.append(dt, dd);
  return wrap;
}

function ensureRequestDetail(item) {
  const id = String(item.id);
  const existing = requestDetailStates.get(id);
  if (existing && existing.status !== 'error') return;
  const pending = { status: 'loading' };
  requestDetailStates.set(id, pending);
  const detailId = item.detail_id == null ? id : String(item.detail_id);
  fetchJson(`/api/requests/${detailId}`, { method: 'GET' })
    .then(({ data }) => {
      if (requestDetailStates.get(id) !== pending) return;
      requestDetailStates.set(id, { status: 'ready', data });
      updateRequestExpansionUi(id);
    })
    .catch((error) => {
      if (requestDetailStates.get(id) !== pending) return;
      requestDetailStates.set(id, {
        status: 'error',
        error: error.message || '请求失败',
      });
      updateRequestExpansionUi(id);
    });
}

function retryRequestDetail(id) {
  const key = String(id);
  const item = requestItems.find((entry) => String(entry.id) === key);
  if (!item) return;
  requestDetailStates.delete(key);
  ensureRequestDetail(item);
  updateRequestExpansionUi(key, item);
}

function buildRequestAttemptItem(member, format, finalId) {
  const row = document.createElement('div');
  row.className =
    'flex flex-col gap-1.5 rounded-field border border-base-300 bg-base-200/30 px-2 py-1.5 sm:flex-row sm:items-center';
  const content = document.createElement('div');
  content.className = 'min-w-0 flex-1';
  const meta = document.createElement('div');
  meta.className =
    'flex flex-wrap items-center gap-1.5 text-[10.5px] text-base-content/55';
  const idLabel = document.createElement('span');
  idLabel.className = 'font-mono';
  idLabel.textContent = `#${member.id}`;
  meta.appendChild(idLabel);
  meta.appendChild(requestStatusBadge(member, 'badge-xs'));
  const elapsed = document.createElement('span');
  elapsed.textContent = `${member.elapsed_ms ?? 0} ms`;
  meta.appendChild(elapsed);
  if (member.cache_hit) {
    const cache = document.createElement('span');
    cache.className = 'badge badge-ghost badge-xs';
    cache.textContent = '缓存命中';
    meta.appendChild(cache);
  }
  if (finalId !== null && Number(member.id) === Number(finalId)) {
    const final = document.createElement('span');
    final.className = 'badge badge-ghost badge-xs';
    final.textContent = '最终采用';
    meta.appendChild(final);
  }
  content.appendChild(meta);
  const synth = document.createElement('div');
  synth.className =
    'mt-1 text-[11px] leading-relaxed whitespace-pre-wrap break-words text-base-content/75';
  synth.textContent = member.synth_text
    ? `合成语句：${member.synth_text}`
    : '（未保存合成语句）';
  content.appendChild(synth);
  if (member.error) {
    const error = document.createElement('div');
    error.className = 'mt-1 break-words text-[10.5px] leading-relaxed text-error';
    error.textContent = `错误：${member.error}`;
    content.appendChild(error);
  }
  row.appendChild(content);
  if (member.has_audio) {
    row.appendChild(buildRequestMemberAudio(member, format));
  }
  return row;
}

function buildRequestSegmentSection(item) {
  const id = String(item.id);
  const wrap = document.createElement('div');
  wrap.className = 'grid gap-2.5';
  const state = requestDetailStates.get(id);
  const detail = state && state.status === 'ready' ? state.data || {} : null;

  if (!state || state.status === 'loading') {
    const loading = document.createElement('div');
    loading.className = 'flex items-center gap-1.5 text-[11px] text-base-content/55';
    const spinner = document.createElement('span');
    spinner.className = 'loading loading-spinner loading-xs';
    const label = document.createElement('span');
    label.textContent = '正在加载详细分段…';
    loading.append(spinner, label);
    wrap.appendChild(loading);
    return wrap;
  }
  if (state.status === 'error') {
    const error = document.createElement('div');
    error.className =
      'flex flex-wrap items-center justify-between gap-2 rounded-field border border-error/30 bg-error/10 px-2.5 py-2 text-[11px] text-error';
    const message = document.createElement('span');
    message.className = 'break-words';
    message.textContent = `加载分段详情失败：${state.error || '未知错误'}`;
    const retry = document.createElement('button');
    retry.type = 'button';
    retry.className = 'btn btn-ghost btn-xs';
    retry.textContent = '重试';
    retry.addEventListener('click', () => retryRequestDetail(item.id));
    error.append(message, retry);
    wrap.appendChild(error);
    return wrap;
  }

  const members = Array.isArray(item.members) ? item.members : [];
  const segments = Array.isArray(detail?.segments) ? detail.segments : null;
  const storedCount = Number(item.segment_count || 0);
  const segmented =
    requestIsSegmented(item) ||
    storedCount > 0 ||
    Boolean(segments && segments.length > 0);

  if (segmented && segments === null) {
    const note = document.createElement('div');
    note.className =
      'rounded-field border border-warning/40 bg-warning/10 px-2.5 py-2 text-[11px] leading-relaxed text-warning';
    note.textContent = '历史记录未保存原始分段明细，无法精确还原；以下显示已保存的整段播报文本。';
    wrap.appendChild(note);
    if (item.spoken_text) {
      const spoken = document.createElement('div');
      spoken.className =
        'max-h-48 overflow-y-auto rounded-field border border-base-300 bg-base-100 px-2.5 py-2 text-[12px] leading-relaxed whitespace-pre-wrap break-words text-base-content/85';
      spoken.textContent = item.spoken_text;
      wrap.appendChild(spoken);
    }
    return wrap;
  }

  if (!segmented) {
    const info = document.createElement('div');
    info.className =
      'rounded-field border border-base-300 bg-base-100 px-2.5 py-2 text-[11px] text-base-content/55';
    info.textContent = '本条未启用分段，按整段文本合成。';
    wrap.appendChild(info);
    return wrap;
  }

  const segmentTexts = segments || [];
  const maxMemberIndex = members.reduce((max, member) => {
    const index = Number(member.segment_index);
    return Number.isFinite(index) ? Math.max(max, index + 1) : max;
  }, 0);
  const segmentCount = Math.max(storedCount, segmentTexts.length, maxMemberIndex);
  const successful = Number(item.successful_segments ?? 0);
  const section = document.createElement('section');
  const headingRow = document.createElement('div');
  headingRow.className = 'flex flex-wrap items-center gap-1.5';
  const heading = document.createElement('h4');
  heading.className = 'text-[11.5px] font-semibold text-base-content/80';
  heading.textContent = `分段明细（共 ${segmentCount} 段）`;
  headingRow.appendChild(heading);
  const progressBadge = document.createElement('span');
  progressBadge.className = `badge badge-xs ${
    item.complete ? 'badge-ghost' : 'badge-warning'
  }`;
  progressBadge.textContent = item.complete
    ? `成功 ${successful}/${segmentCount} 段`
    : `已完成 ${successful}/${segmentCount} 段`;
  headingRow.appendChild(progressBadge);
  section.appendChild(headingRow);

  const list = document.createElement('ol');
  list.className = 'mt-1.5 grid max-h-80 gap-1.5 overflow-y-auto pr-1';
  const outOfRange = [];
  for (let index = 0; index < segmentCount; index += 1) {
    const segmentText = String(segmentTexts[index] ?? '');
    const attempts = members
      .filter((member) => member.segment_index != null && Number(member.segment_index) === index)
      .sort((left, right) => Number(left.id) - Number(right.id));
    const finalAttempt = finalAttemptFor(attempts);
    const li = document.createElement('li');
    li.className = 'rounded-field border border-base-300 bg-base-100 px-2.5 py-2';
    const head = document.createElement('div');
    head.className =
      'flex flex-wrap items-center gap-1.5 text-[10.5px] text-base-content/55';
    const indexLabel = document.createElement('span');
    indexLabel.className = 'font-mono';
    indexLabel.textContent = `第 ${index + 1} / ${segmentCount} 段`;
    head.appendChild(indexLabel);
    if (segmentText) {
      const chars = document.createElement('span');
      chars.textContent = `${requestCharCount(segmentText)} 字`;
      head.appendChild(chars);
    }
    if (attempts.length === 0) {
      const missing = document.createElement('span');
      missing.className = 'badge badge-warning badge-xs';
      missing.textContent = '缺失';
      head.appendChild(missing);
    }
    li.appendChild(head);
    const text = document.createElement('div');
    text.className = `mt-1 text-[12px] leading-relaxed whitespace-pre-wrap break-words ${
      segmentText ? 'text-base-content/90' : 'text-base-content/35'
    }`;
    text.textContent = segmentText || '（未保存该分段文本）';
    li.appendChild(text);
    const attemptsWrap = document.createElement('div');
    attemptsWrap.className = 'mt-1.5 grid gap-1';
    if (attempts.length === 0) {
      const missing = document.createElement('div');
      missing.className = 'text-[10.5px] text-warning';
      missing.textContent = '未收到该分段的合成记录。';
      attemptsWrap.appendChild(missing);
    } else {
      for (const member of attempts) {
        attemptsWrap.appendChild(
          buildRequestAttemptItem(member, item.format, finalAttempt?.id ?? null),
        );
      }
    }
    li.appendChild(attemptsWrap);
    list.appendChild(li);
  }
  for (const member of members) {
    const index = Number(member.segment_index);
    if (
      member.segment_index == null ||
      !Number.isFinite(index) ||
      index < 0 ||
      index >= segmentCount
    ) {
      outOfRange.push(member);
    }
  }
  if (outOfRange.length > 0) {
    const extra = document.createElement('li');
    extra.className =
      'rounded-field border border-dashed border-base-300 bg-base-200/30 px-2.5 py-2';
    const extraHeading = document.createElement('div');
    extraHeading.className = 'text-[10.5px] text-base-content/55';
    extraHeading.textContent = '其他分段记录';
    extra.appendChild(extraHeading);
    const extraWrap = document.createElement('div');
    extraWrap.className = 'mt-1.5 grid gap-1';
    for (const member of outOfRange.sort((left, right) => Number(left.id) - Number(right.id))) {
      extraWrap.appendChild(buildRequestAttemptItem(member, item.format, null));
    }
    extra.appendChild(extraWrap);
    list.appendChild(extra);
  }
  section.appendChild(list);
  wrap.appendChild(section);
  return wrap;
}

function buildRequestExpansionContent(item) {
  const wrap = document.createElement('div');
  wrap.className = 'grid gap-3';
  wrap.appendChild(buildRequestSegmentSection(item));
  appendDetailTextBox(wrap, '原始输入', item.input_text, '（无原文）');
  if (item.error) {
    const errorSection = document.createElement('section');
    const errorHeading = document.createElement('h4');
    errorHeading.className = 'text-[11.5px] font-semibold text-error';
    errorHeading.textContent = '错误信息';
    const errorBox = document.createElement('div');
    errorBox.className =
      'mt-1.5 break-words rounded-field border border-error/30 bg-error/10 px-2.5 py-2 text-[11.5px] leading-relaxed text-error whitespace-pre-wrap';
    errorBox.textContent = item.error;
    errorSection.append(errorHeading, errorBox);
    wrap.appendChild(errorSection);
  }
  const metaSection = document.createElement('section');
  const metaHeading = document.createElement('h4');
  metaHeading.className = 'text-[11.5px] font-semibold text-base-content/80';
  metaHeading.textContent = '请求信息';
  const meta = document.createElement('dl');
  meta.className = 'mt-1.5 grid grid-cols-2 gap-x-3 gap-y-2 sm:grid-cols-4';
  meta.append(
    requestMetaItem('摘要策略', item.summary_strategy || '-'),
    requestMetaItem('音色', item.voice || '-'),
    requestMetaItem('语速', `${Number(item.speed || 0).toFixed(2)}x`),
    requestMetaItem('耗时', `${item.elapsed_ms ?? 0} ms`),
    requestMetaItem('状态码', String(item.status ?? '-')),
    requestMetaItem('分段', requestIsSegmented(item) ? requestSegmentProgress(item) : '整段'),
    requestMetaItem('缓存命中', item.cache_hit ? '是' : '否'),
    requestMetaItem('原始字数', String(item.input_chars ?? 0)),
    requestMetaItem('播报字数', String(item.spoken_chars ?? 0)),
  );
  metaSection.append(metaHeading, meta);
  wrap.appendChild(metaSection);
  return wrap;
}

function buildRequestDetailRow(item) {
  const row = document.createElement('tr');
  row.dataset.requestDetailFor = String(item.id);
  row.className = 'bg-base-200/20';
  const cell = document.createElement('td');
  cell.colSpan = 14;
  cell.className = 'px-3 py-3 align-top';
  const content = document.createElement('div');
  content.dataset.requestExpansionContent = String(item.id);
  content.className = 'rounded-box border border-base-300 bg-base-100 p-3';
  content.appendChild(buildRequestExpansionContent(item));
  cell.appendChild(content);
  row.appendChild(cell);
  return row;
}

function buildRequestExpandButton(item) {
  const id = String(item.id);
  const expanded = expandedRequestIds.has(id);
  const button = document.createElement('button');
  button.type = 'button';
  button.className = 'btn btn-ghost btn-xs';
  button.dataset.requestExpand = id;
  button.setAttribute('aria-expanded', expanded ? 'true' : 'false');
  button.title = '展开查看详细分段';
  button.textContent = expanded ? '收起' : '展开分段';
  button.addEventListener('click', () => toggleRequestExpanded(id));
  return button;
}

function toggleRequestExpanded(id) {
  const key = String(id);
  const item = requestItems.find((entry) => String(entry.id) === key);
  if (!item) return;
  if (expandedRequestIds.has(key)) {
    expandedRequestIds.delete(key);
  } else {
    expandedRequestIds.add(key);
    ensureRequestDetail(item);
  }
  syncRequestExpansionDom(key, item);
}

function renderRequestExpansionContent(node, item, force = false) {
  const id = String(item.id);
  const state = requestDetailStates.get(id) || null;
  const itemKey = JSON.stringify(item);
  if (
    !force &&
    node.childNodes.length &&
    node._requestExpansionItem === itemKey &&
    node._requestExpansionState === state
  ) {
    return;
  }
  node.replaceChildren(buildRequestExpansionContent(item));
  node._requestExpansionItem = itemKey;
  node._requestExpansionState = state;
}

function renderRequestSegmentBlock(node, item, force = false) {
  const id = String(item.id);
  const state = requestDetailStates.get(id) || null;
  const itemKey = JSON.stringify(item);
  if (
    !force &&
    node.childNodes.length &&
    node._requestExpansionItem === itemKey &&
    node._requestExpansionState === state
  ) {
    return;
  }
  node.replaceChildren(buildRequestSegmentSection(item));
  node._requestExpansionItem = itemKey;
  node._requestExpansionState = state;
}

function syncRequestExpansionDom(id, item) {
  const expanded = expandedRequestIds.has(id);
  const updateButton = (node) => {
    const button = node.querySelector('[data-request-expand]');
    if (!button) return;
    button.setAttribute('aria-expanded', expanded ? 'true' : 'false');
    button.textContent = expanded ? '收起' : '展开分段';
  };

  const rowEntry = requestNodeCaches.row.get(id);
  if (rowEntry) {
    updateButton(rowEntry.node);
    if (expanded) {
      if (!rowEntry.detailNode) rowEntry.detailNode = buildRequestDetailRow(item);
      if (rowEntry.node.nextSibling !== rowEntry.detailNode) {
        rowEntry.node.after(rowEntry.detailNode);
      }
      const content = rowEntry.detailNode.querySelector('[data-request-expansion-content]');
      if (content) renderRequestExpansionContent(content, item);
    } else if (rowEntry.detailNode) {
      rowEntry.detailNode.remove();
      rowEntry.detailNode = null;
    }
  }

  const cardEntry = requestNodeCaches.card.get(id);
  if (cardEntry) {
    updateButton(cardEntry.node);
    const details = cardEntry.node.querySelector('[data-request-card-details]');
    const content = details?.querySelector('[data-request-expansion-content]');
    if (details && content) {
      details.classList.toggle('hidden', !expanded);
      if (expanded) renderRequestExpansionContent(content, item);
      else content.replaceChildren();
    }
  }
}

function updateRequestExpansionUi(id, itemOverride = null) {
  const key = String(id);
  const item =
    itemOverride || requestItems.find((entry) => String(entry.id) === key);
  if (!item) return;
  document.querySelectorAll('[data-request-expansion-content]').forEach((node) => {
    if (node.dataset.requestExpansionContent !== key) return;
    const cardDetails = node.closest('[data-request-card-details]');
    if (cardDetails && cardDetails.classList.contains('hidden')) return;
    renderRequestExpansionContent(node, item, true);
  });
  document.querySelectorAll('[data-request-detail-segments]').forEach((node) => {
    if (node.dataset.requestDetailSegments !== key) return;
    renderRequestSegmentBlock(node, item, true);
  });
}

function forgetRequestDetailUi(id) {
  const key = String(id);
  expandedRequestIds.delete(key);
  requestDetailStates.delete(key);
}

function buildRequestRow(item) {
  const row = document.createElement('tr');
  row.className = 'hover:bg-base-200/40';
  const checkCell = document.createElement('td');
  checkCell.className = 'w-8';
  checkCell.appendChild(requestCheckbox(item));
  row.appendChild(checkCell);
  const timeCell = document.createElement('td');
  timeCell.className = 'whitespace-nowrap font-mono text-[11px]';
  const idLine = document.createElement('div');
  idLine.className = 'text-[10.5px] text-base-content/45';
  idLine.textContent = requestIdLabel(item);
  const timeLine = document.createElement('div');
  timeLine.textContent = formatClock(item.created_at);
  timeCell.append(idLine, timeLine);
  row.appendChild(timeCell);
  const voice = addCell(
    row,
    item.voice || '-',
    'max-w-[190px] truncate font-mono text-[11px]',
  );
  voice.title = item.voice || '';
  addCell(
    row,
    (item.format || '-').toUpperCase(),
    'whitespace-nowrap font-mono text-[11px]',
  );
  addSentenceCell(row, requestSentence(item));
  addAudioCell(row, item);
  addCell(
    row,
    `${Number(item.speed || 0).toFixed(2)}x`,
    'whitespace-nowrap text-right font-mono text-[11px]',
  );
  addCell(row, String(item.input_chars ?? 0), 'text-right font-mono text-[11px]');
  addCell(row, String(item.spoken_chars ?? 0), 'text-right font-mono text-[11px]');
  addCell(row, String(item.bytes ?? 0), 'text-right font-mono text-[11px]');

  const statusCell = document.createElement('td');
  statusCell.appendChild(requestStatusBadge(item));
  const progress = requestSegmentProgress(item);
  if (progress) {
    const progressLine = document.createElement('div');
    progressLine.className = `mt-0.5 text-[10px] ${
      item.complete ? 'text-base-content/45' : 'text-warning'
    }`;
    progressLine.textContent = progress;
    statusCell.appendChild(progressLine);
  }
  row.appendChild(statusCell);

  addCell(row, `${item.elapsed_ms ?? 0} ms`, 'whitespace-nowrap text-right font-mono text-[11px]');
  const errorCell = addCell(
    row,
    item.error ? item.error : '—',
    `max-w-[180px] truncate text-[11px] ${item.error ? 'text-error' : 'text-base-content/30'}`,
  );
  errorCell.title = item.error || '';
  const actionCell = document.createElement('td');
  actionCell.className = 'request-actions-cell space-x-0.5';
  const expandBtn = buildRequestExpandButton(item);
  const detailBtn = document.createElement('button');
  detailBtn.type = 'button';
  detailBtn.className = 'btn btn-ghost btn-xs';
  detailBtn.textContent = '详情';
  detailBtn.addEventListener('click', () => openRequestDetail(item, detailBtn));
  const deleteBtn = document.createElement('button');
  deleteBtn.type = 'button';
  deleteBtn.className = 'btn btn-ghost btn-xs text-error';
  deleteBtn.textContent = '删除';
  deleteBtn.addEventListener('click', () => deleteSingleRequest(item));
  actionCell.append(expandBtn, detailBtn, deleteBtn);
  row.appendChild(actionCell);
  return row;
}

function buildRequestCard(item) {
  const card = document.createElement('article');
  card.className = 'min-w-0 rounded-box border border-base-300 bg-base-100 p-3 shadow-xs';

  const head = document.createElement('div');
  head.className = 'flex items-start justify-between gap-2';
  const headInfo = document.createElement('div');
  headInfo.className = 'flex min-w-0 items-start gap-2';
  const check = requestCheckbox(item);
  check.classList.add('mt-0.5', 'shrink-0');
  const headText = document.createElement('div');
  headText.className = 'min-w-0';
  const time = document.createElement('div');
  time.className = 'font-mono text-[11.5px] text-base-content/70';
  time.textContent = `${requestIdLabel(item)} · ${formatClock(item.created_at)}`;
  const badges = document.createElement('div');
  badges.className = 'mt-1 flex flex-wrap items-center gap-1';
  const formatBadge = document.createElement('span');
  formatBadge.className = 'badge badge-ghost badge-xs font-mono';
  formatBadge.textContent = (item.format || '-').toUpperCase();
  badges.append(formatBadge);
  if (requestIsSegmented(item)) {
    const segmentBadge = document.createElement('span');
    segmentBadge.className = `badge badge-xs ${
      item.complete ? 'badge-ghost' : 'badge-warning'
    }`;
    segmentBadge.textContent = requestSegmentProgress(item);
    badges.appendChild(segmentBadge);
  }
  if (item.cache_hit) {
    const hitBadge = document.createElement('span');
    hitBadge.className = 'badge badge-success badge-xs';
    hitBadge.textContent = '缓存命中';
    badges.appendChild(hitBadge);
  }
  headText.append(time, badges);
  headInfo.append(check, headText);
  const headRight = document.createElement('div');
  headRight.className = 'flex shrink-0 flex-col items-end gap-1';
  const headActions = document.createElement('div');
  headActions.className = 'flex items-center gap-0.5';
  const expandBtn = buildRequestExpandButton(item);
  const detailBtn = document.createElement('button');
  detailBtn.type = 'button';
  detailBtn.className = 'btn btn-ghost btn-xs';
  detailBtn.textContent = '详情';
  detailBtn.addEventListener('click', () => openRequestDetail(item, detailBtn));
  const deleteBtn = document.createElement('button');
  deleteBtn.type = 'button';
  deleteBtn.className = 'btn btn-ghost btn-xs text-error';
  deleteBtn.textContent = '删除';
  deleteBtn.addEventListener('click', () => deleteSingleRequest(item));
  headActions.append(expandBtn, detailBtn, deleteBtn);
  headRight.append(requestStatusBadge(item, 'badge-sm'), headActions);
  head.append(headInfo, headRight);

  const textBlock = document.createElement('div');
  textBlock.className = 'mt-2.5 rounded-field bg-base-200/40 p-2.5';
  const textHead = document.createElement('div');
  textHead.className = 'flex flex-wrap items-center gap-1.5';
  const textLabel = document.createElement('span');
  textLabel.className = 'text-[10.5px] font-medium text-base-content/50';
  textLabel.textContent = '完整语句';
  textHead.appendChild(textLabel);
  const sentence = requestSentence(item);
  const text = document.createElement('div');
  text.className = `mt-1 whitespace-pre-wrap break-words text-[12.5px] leading-relaxed ${
    sentence ? 'text-base-content/85' : 'text-base-content/30'
  }`;
  text.textContent = sentence || '—';
  textBlock.append(textHead, text);

  const detailsWrap = document.createElement('div');
  detailsWrap.dataset.requestCardDetails = '1';
  detailsWrap.className = 'mt-2.5 hidden';
  const detailsContent = document.createElement('div');
  detailsContent.dataset.requestExpansionContent = String(item.id);
  detailsWrap.appendChild(detailsContent);

  const audioBlock = document.createElement('div');
  audioBlock.className = 'mt-2.5';
  if (item.has_full_audio) {
    audioBlock.appendChild(buildRequestAudio(item, { mobile: true }));
  } else {
    const empty = document.createElement('div');
    empty.className =
      'rounded-field border border-dashed border-base-300 px-2.5 py-2 text-[11px] text-base-content/35';
    empty.textContent = item.has_audio
      ? '分段音频不完整，请在展开分段或详情中试听各分段音频。'
      : '无音频文件';
    audioBlock.appendChild(empty);
  }

  const meta = document.createElement('dl');
  meta.className =
    'mt-2.5 grid grid-cols-2 gap-x-3 gap-y-2 border-t border-base-300/70 pt-2.5';
  const voice = requestMetaItem('音色', item.voice || '-');
  voice.className = 'col-span-2 min-w-0';
  meta.append(
    voice,
    requestMetaItem('语速', `${Number(item.speed || 0).toFixed(2)}x`),
    requestMetaItem('原始字数', String(item.input_chars ?? 0)),
    requestMetaItem('播报字数', String(item.spoken_chars ?? 0)),
    requestMetaItem('音频大小', `${formatBytes(item.bytes ?? 0)} (${item.bytes ?? 0} B)`),
    requestMetaItem('耗时', `${item.elapsed_ms ?? 0} ms`),
    requestMetaItem('摘要策略', item.summary_strategy || '-'),
  );

  card.append(head, textBlock, detailsWrap, audioBlock, meta);
  if (item.error) {
    const error = document.createElement('div');
    error.className =
      'mt-2.5 break-words rounded-field border border-error/30 bg-error/10 px-2.5 py-2 text-[11px] leading-relaxed text-error';
    error.textContent = `错误：${item.error}`;
    card.appendChild(error);
  }
  return card;
}

function buildEmptyRequestRow() {
  const row = document.createElement('tr');
  row.dataset.emptyPlaceholder = '1';
  const cell = addCell(
    row,
    '暂无合成请求记录',
    'py-8 text-center text-[12px] text-base-content/45',
  );
  cell.colSpan = 14;
  return row;
}

function buildEmptyRequestCard() {
  const empty = document.createElement('div');
  empty.dataset.emptyPlaceholder = '1';
  empty.className =
    'rounded-box border border-base-300 px-3 py-8 text-center text-[12px] text-base-content/45';
  empty.textContent = '暂无合成请求记录';
  return empty;
}

// Keep existing rows/cards (and their <audio> elements) connected across polls,
// otherwise rebuilding the list interrupts playback every refresh cycle.
function reconcileRequestContainer(container, cache, requests, buildNode, buildEmpty) {
  for (const child of [...container.children]) {
    if (child.dataset.emptyPlaceholder) child.remove();
  }

  if (requests.length === 0) {
    for (const entry of cache.values()) {
      entry.node.remove();
      if (entry.detailNode) entry.detailNode.remove();
    }
    cache.clear();
    container.appendChild(buildEmpty());
    return;
  }

  const liveIds = new Set(requests.map((item) => String(item.id)));
  for (const [id, entry] of cache) {
    if (!liveIds.has(id)) {
      entry.node.remove();
      if (entry.detailNode) entry.detailNode.remove();
      cache.delete(id);
    }
  }

  const desired = [];
  requests.forEach((item) => {
    const id = String(item.id);
    const fingerprint = JSON.stringify(item);
    let entry = cache.get(id);
    if (!entry || entry.fingerprint !== fingerprint) {
      const previous = entry;
      const node = buildNode(item);
      node.dataset.requestNode = '1';
      if (previous) {
        const oldAudios = new Map();
        previous.node.querySelectorAll('audio[data-audio-key]').forEach((audio) => {
          oldAudios.set(audio.dataset.audioKey, audio);
        });
        node.querySelectorAll('audio[data-audio-key]').forEach((audio) => {
          const oldAudio = oldAudios.get(audio.dataset.audioKey);
          if (!oldAudio) return;
          oldAudio.className = audio.className;
          oldAudio.title = audio.title;
          audio.replaceWith(oldAudio);
        });
      }
      if (previous && previous.node.parentNode) previous.node.replaceWith(node);
      entry = {
        node,
        fingerprint,
        detailNode: previous ? previous.detailNode || null : null,
      };
      cache.set(id, entry);
    }
    desired.push(entry.node);
  });

  let cursor = container.firstChild;
  for (const node of desired) {
    if (cursor === node) cursor = cursor.nextSibling;
    else container.insertBefore(node, cursor);
  }
}

function requestPageNumbers(current, totalPages) {
  if (totalPages <= 1) return [1];
  if (totalPages <= 7) {
    return Array.from({ length: totalPages }, (_, index) => index + 1);
  }
  const pages = new Set([1, totalPages, current, current - 1, current + 1]);
  if (current <= 4) {
    for (const page of [2, 3, 4, 5]) pages.add(page);
  }
  if (current >= totalPages - 3) {
    for (const page of [totalPages - 1, totalPages - 2, totalPages - 3, totalPages - 4]) {
      pages.add(page);
    }
  }
  const sorted = [...pages]
    .filter((page) => page >= 1 && page <= totalPages)
    .sort((a, b) => a - b);
  const items = [];
  let previous = 0;
  for (const page of sorted) {
    if (previous && page - previous > 1) items.push('ellipsis');
    items.push(page);
    previous = page;
  }
  return items;
}

function goToRequestPage(page) {
  const pages = Math.max(1, Math.ceil(requestTotal / requestLimit));
  const target = Math.min(Math.max(1, page), pages);
  const nextOffset = (target - 1) * requestLimit;
  if (nextOffset === requestOffset) return;
  requestOffset = nextOffset;
  selectedRequestIds.clear();
  loadRequests(true);
}

function jumpToRequestPageFromInput() {
  const pages = Math.max(1, Math.ceil(requestTotal / requestLimit));
  if (requestTotal === 0 || pages <= 1) return;
  const raw = Number($('requests-jump-input').value);
  if (!Number.isInteger(raw) || raw < 1 || raw > pages) {
    toast(`请输入 1–${pages} 之间的页码`, 'error');
    return;
  }
  goToRequestPage(raw);
}

function renderRequestPager(total) {
  const page = total > 0 ? Math.floor(requestOffset / requestLimit) + 1 : 0;
  const pages = Math.max(1, Math.ceil(total / requestLimit));
  const hasPrev = total > 0 && page > 1;
  const hasNext = total > 0 && page < pages;
  $('requests-page-info').textContent =
    total > 0 ? `第 ${page} / ${pages} 页 · 共 ${total} 条` : '第 0 页 · 共 0 条';
  $('requests-first-btn').disabled = !hasPrev;
  $('requests-prev-btn').disabled = !hasPrev;
  $('requests-next-btn').disabled = !hasNext;
  $('requests-last-btn').disabled = !hasNext;

  const numbers = $('requests-page-numbers');
  numbers.replaceChildren();
  if (total > 0 && pages > 1) {
    for (const item of requestPageNumbers(page, pages)) {
      if (item === 'ellipsis') {
        const gap = document.createElement('span');
        gap.className = 'px-0.5 text-base-content/40';
        gap.textContent = '…';
        numbers.appendChild(gap);
        continue;
      }
      const button = document.createElement('button');
      button.type = 'button';
      const active = item === page;
      button.className = `btn btn-xs min-w-[1.9rem] px-1.5 ${
        active ? 'btn-primary' : 'btn-ghost'
      }`;
      button.textContent = String(item);
      button.title = `第 ${item} 页`;
      if (active) button.setAttribute('aria-current', 'page');
      button.addEventListener('click', () => goToRequestPage(item));
      numbers.appendChild(button);
    }
  }

  const jumpInput = $('requests-jump-input');
  const jumpButton = $('requests-jump-btn');
  const canJump = total > 0 && pages > 1;
  jumpInput.disabled = !canJump;
  jumpButton.disabled = !canJump;
  jumpInput.max = String(pages);
  jumpInput.placeholder = String(page || 1);
  if (document.activeElement !== jumpInput) jumpInput.value = String(page || 1);
}

function renderRequests(requests, total = requests.length) {
  requestItems = requests;
  const from = total === 0 ? 0 : requestOffset + 1;
  const to = Math.min(requestOffset + requests.length, total);
  const limitText = currentSettings
    ? `保留上限 ${currentSettings.requests_max_count ?? 100} 条 / ${formatBytes(currentSettings.requests_max_bytes || 0)}`
    : '按设置自动清理';
  $('requests-summary').textContent =
    `匹配 ${total} 条（分段播报按一次请求合并），显示 ${from}-${to} · ${limitText} · 刷新于 ${formatClock(Date.now())}`;
  reconcileRequestContainer(
    $('requests-body'),
    requestNodeCaches.row,
    requests,
    buildRequestRow,
    buildEmptyRequestRow,
  );
  reconcileRequestContainer(
    $('requests-cards'),
    requestNodeCaches.card,
    requests,
    buildRequestCard,
    buildEmptyRequestCard,
  );
  for (const item of requests) {
    syncRequestExpansionDom(String(item.id), item);
  }
  renderRequestPager(total);
  updateRequestSelectionUi();
}

function dateInputToMs(value, endOfDay = false) {
  const raw = String(value || '');
  if (!/^\d{4}-\d{2}-\d{2}$/.test(raw)) return null;
  const [year, month, day] = raw.split('-').map(Number);
  const date = endOfDay
    ? new Date(year, month - 1, day, 23, 59, 59, 999)
    : new Date(year, month - 1, day, 0, 0, 0, 0);
  if (
    date.getFullYear() !== year ||
    date.getMonth() !== month - 1 ||
    date.getDate() !== day
  ) {
    return null;
  }
  return date.getTime();
}

function parseSortValue(value) {
  const [rawSort, rawOrder] = String(value || 'time:desc').split(':');
  const allowed = ['time', 'elapsed_ms', 'bytes', 'status'];
  return [
    allowed.includes(rawSort) ? rawSort : 'time',
    rawOrder === 'asc' ? 'asc' : 'desc',
  ];
}

function requestFilterPayload() {
  const payload = {};
  if (requestFilter.q) payload.q = requestFilter.q;
  if (requestFilter.format) payload.format = requestFilter.format;
  if (requestFilter.status) payload.status = requestFilter.status;
  const fromMs = dateInputToMs(requestFilter.fromDate, false);
  const toMs = dateInputToMs(requestFilter.toDate, true);
  if (fromMs !== null) payload.from_ms = fromMs;
  if (toMs !== null) payload.to_ms = toMs;
  return payload;
}

function requestQueryParams(includePaging = true) {
  const params = new URLSearchParams();
  const payload = requestFilterPayload();
  for (const [key, value] of Object.entries(payload)) {
    params.set(key, String(value));
  }
  params.set('sort', requestFilter.sort || 'time');
  params.set('order', requestFilter.order || 'desc');
  params.set('grouped', '1');
  if (includePaging) {
    params.set('limit', String(requestLimit));
    params.set('offset', String(requestOffset));
  }
  return params;
}

function persistRequestFilterState() {
  const params = new URLSearchParams();
  if (requestFilter.q) params.set('q', requestFilter.q);
  if (requestFilter.format) params.set('format', requestFilter.format);
  if (requestFilter.status) params.set('status', requestFilter.status);
  if (requestFilter.fromDate) params.set('from', requestFilter.fromDate);
  if (requestFilter.toDate) params.set('to', requestFilter.toDate);
  if (requestFilter.sort !== 'time' || requestFilter.order !== 'desc') {
    params.set('sort', requestFilter.sort);
    params.set('order', requestFilter.order);
  }
  if (requestLimit !== DEFAULT_REQUEST_PAGE_LIMIT) params.set('limit', String(requestLimit));

  const url = new URL(window.location.href);
  for (const key of ['q', 'format', 'status', 'from', 'to', 'sort', 'order', 'limit']) {
    url.searchParams.delete(key);
  }
  for (const [key, value] of params) url.searchParams.set(key, value);
  window.history.replaceState(null, '', `${url.pathname}${url.search}${url.hash}`);

  writeStorage(
    REQUEST_FILTER_STORAGE_KEY,
    JSON.stringify({ filter: requestFilter, limit: requestLimit }),
  );
}

function sanitizeRequestFilterState(raw) {
  const filter = createDefaultRequestFilter();
  let limitValue = DEFAULT_REQUEST_PAGE_LIMIT;
  if (!raw || typeof raw !== 'object') return { filter, limit: limitValue };
  if (typeof raw.q === 'string') filter.q = raw.q.trim();
  if (raw.format === 'wav' || raw.format === 'mp3') filter.format = raw.format;
  if (raw.status === 'success' || raw.status === 'failed') filter.status = raw.status;
  if (/^\d{4}-\d{2}-\d{2}$/.test(String(raw.fromDate || ''))) filter.fromDate = raw.fromDate;
  if (/^\d{4}-\d{2}-\d{2}$/.test(String(raw.toDate || ''))) filter.toDate = raw.toDate;
  const [sort, order] = parseSortValue(
    raw.sort && raw.order ? `${raw.sort}:${raw.order}` : raw.sort,
  );
  filter.sort = sort;
  filter.order = order;
  const limit = Number(raw.limit);
  if (REQUEST_PAGE_LIMITS.includes(limit)) limitValue = limit;
  return { filter, limit: limitValue };
}

function restoreRequestFilterState() {
  const url = new URL(window.location.href);
  const urlKeys = ['q', 'format', 'status', 'from', 'to', 'sort', 'order', 'limit'];
  let raw = null;
  if (urlKeys.some((key) => url.searchParams.has(key))) {
    raw = {
      q: url.searchParams.get('q') || '',
      format: url.searchParams.get('format') || '',
      status: url.searchParams.get('status') || '',
      fromDate: url.searchParams.get('from') || '',
      toDate: url.searchParams.get('to') || '',
      sort: url.searchParams.get('sort') || 'time',
      order: url.searchParams.get('order') || 'desc',
      limit: url.searchParams.get('limit') || String(DEFAULT_REQUEST_PAGE_LIMIT),
    };
  } else {
    const saved = readStorage(REQUEST_FILTER_STORAGE_KEY);
    if (saved) {
      try {
        const parsed = JSON.parse(saved);
        if (parsed && typeof parsed === 'object') {
          raw = { ...(parsed.filter || {}), limit: parsed.limit };
        }
      } catch {
        raw = null;
      }
    }
  }
  const state = sanitizeRequestFilterState(raw);
  requestFilter = state.filter;
  requestLimit = state.limit;
  syncRequestFilterUi();
}

function syncRequestFilterUi() {
  $('req-filter-q').value = requestFilter.q;
  $('req-filter-format').value = requestFilter.format;
  $('req-filter-status').value = requestFilter.status;
  $('req-filter-from').value = requestFilter.fromDate;
  $('req-filter-to').value = requestFilter.toDate;
  $('req-page-limit').value = String(requestLimit);
  const sortSelect = $('req-sort');
  const sortValue = `${requestFilter.sort}:${requestFilter.order}`;
  if (Array.from(sortSelect.options).some((option) => option.value === sortValue)) {
    sortSelect.value = sortValue;
  } else {
    requestFilter.sort = 'time';
    requestFilter.order = 'desc';
    sortSelect.value = 'time:desc';
  }
  updateActiveFilterBadge();
}

function updateActiveFilterBadge() {
  const badge = $('req-filter-active-count');
  if (!badge) return;
  const count = ['q', 'format', 'status', 'fromDate', 'toDate'].filter(
    (key) => Boolean(requestFilter[key]),
  ).length;
  badge.textContent = `${count} 项筛选生效`;
  badge.classList.toggle('hidden', count === 0);
}

function readRequestFilterFromUi() {
  const [sort, order] = parseSortValue($('req-sort').value);
  const rawLimit = Number($('req-page-limit').value);
  return {
    filter: {
      q: $('req-filter-q').value.trim(),
      format: $('req-filter-format').value,
      status: $('req-filter-status').value,
      fromDate: $('req-filter-from').value,
      toDate: $('req-filter-to').value,
      sort,
      order,
    },
    limit: REQUEST_PAGE_LIMITS.includes(rawLimit) ? rawLimit : DEFAULT_REQUEST_PAGE_LIMIT,
  };
}

async function loadRequests(showError = false) {
  try {
    const params = requestQueryParams(true);
    const { data } = await fetchJson(`/api/requests?${params.toString()}`, { method: 'GET' });
    requestTotal = Number(data.total ?? 0);
    let requests = Array.isArray(data.requests) ? data.requests : [];
    if (requests.length === 0 && requestTotal > 0 && requestOffset > 0) {
      requestOffset = Math.max(0, Math.floor((requestTotal - 1) / requestLimit) * requestLimit);
      return loadRequests(showError);
    }
    renderRequests(requests, requestTotal);
    return true;
  } catch (error) {
    if (showError) toast(error.message, 'error');
    return false;
  }
}

function applyRequestFilters() {
  const { filter, limit } = readRequestFilterFromUi();
  const fromMs = dateInputToMs(filter.fromDate, false);
  const toMs = dateInputToMs(filter.toDate, true);
  if (fromMs !== null && toMs !== null && fromMs > toMs) {
    toast('开始日期不能晚于结束日期', 'error');
    return false;
  }
  requestFilter = filter;
  requestLimit = limit;
  requestOffset = 0;
  selectedRequestIds.clear();
  updateActiveFilterBadge();
  persistRequestFilterState();
  loadRequests(true);
  return true;
}

function resetRequestFilters() {
  requestFilter = createDefaultRequestFilter();
  requestLimit = DEFAULT_REQUEST_PAGE_LIMIT;
  requestOffset = 0;
  selectedRequestIds.clear();
  syncRequestFilterUi();
  persistRequestFilterState();
  loadRequests(true);
}

async function deleteSingleRequest(item) {
  const id = String(item.id);
  const label = requestIdLabel(item);
  const recordCount = requestIds(item).length;
  const segmentSuffix = recordCount > 1 ? `（含 ${recordCount} 条分段记录）` : '';
  if (
    !(await confirmAction(`确定删除请求 ${label}${segmentSuffix}？对应音频文件也会被删除。`, {
      title: '删除请求',
      confirmText: '删除',
      danger: true,
    }))
  ) {
    return;
  }
  try {
    await fetchJson(`/api/requests/group/${id}`, { method: 'DELETE' });
    selectedRequestIds.delete(id);
    forgetRequestDetailUi(id);
    if (detailRequestId === id) closeRequestDetail();
    toast(`已删除请求 ${label}`, 'success');
    await loadRequests(false);
    if (activeTab === 'diagnostics') loadMetrics(false);
  } catch (error) {
    toast(error.message, 'error');
  }
}

async function deleteSelectedRequests() {
  if (selectedRequestIds.size === 0) return;
  const ids = Array.from(selectedRequestIds);
  if (
    !(await confirmAction(
      `确定删除选中的 ${ids.length} 条请求？完整分段及对应音频文件也会被删除。`,
      { title: '批量删除请求', confirmText: '删除', danger: true },
    ))
  ) {
    return;
  }
  let removed = 0;
  try {
    for (const id of ids) {
      await fetchJson(`/api/requests/group/${id}`, { method: 'DELETE' });
      removed += 1;
      if (detailRequestId === id) closeRequestDetail();
      forgetRequestDetailUi(id);
      selectedRequestIds.delete(id);
    }
    selectedRequestIds.clear();
    toast(`已删除 ${removed} 条请求`, 'success');
    await loadRequests(false);
    if (activeTab === 'diagnostics') loadMetrics(false);
  } catch (error) {
    toast(error.message, 'error');
    updateRequestSelectionUi();
    if (removed > 0) await loadRequests(false);
  }
}

async function clearRequests(all) {
  const message = all
    ? '确定清空全部最近请求记录及音频文件？此操作不可恢复。'
    : '确定清空当前筛选条件下的最近请求记录及音频文件？此操作不可恢复。';
  if (
    !(await confirmAction(message, {
      title: all ? '清空全部请求' : '清空筛选结果',
      confirmText: '清空',
      danger: true,
    }))
  ) {
    return;
  }
  const payload = all ? { grouped: true } : { ...requestFilterPayload(), grouped: true };
  try {
    const { data } = await fetchJson('/api/requests/clear', {
      method: 'POST',
      body: JSON.stringify(payload),
    });
    selectedRequestIds.clear();
    expandedRequestIds.clear();
    requestDetailStates.clear();
    requestOffset = 0;
    if (all || detailRequestId) closeRequestDetail();
    toast(`已清空 ${data.removed ?? 0} 条请求`, 'success');
    await loadRequests(false);
    if (activeTab === 'diagnostics') loadMetrics(false);
  } catch (error) {
    toast(error.message, 'error');
  }
}

function csvEscape(value) {
  const text = value == null ? '' : String(value);
  return `"${text.replaceAll('"', '""')}"`;
}

function buildRequestsCsv(items) {
  const headers = [
    'ID',
    '时间',
    '音色',
    '格式',
    '状态码',
    '耗时(ms)',
    '文本原文',
    '完整语句',
    '播报文本',
    '播报字数',
    '摘要策略',
    '缓存命中',
    '分段',
    '音频字节',
    '错误',
    '有音频',
    '分段记录ID',
  ];
  const rows = items.map((item) => [
    item.id,
    formatClock(item.created_at),
    item.voice || '',
    item.format || '',
    item.status,
    item.elapsed_ms ?? 0,
    item.input_text || '',
    requestSentence(item),
    item.spoken_text || '',
    item.spoken_chars ?? 0,
    item.summary_strategy || '',
    item.cache_hit ? '是' : '否',
    requestIsSegmented(item) ? requestSegmentProgress(item) : '整段',
    item.bytes ?? 0,
    item.error || '',
    item.has_full_audio ? '是' : item.has_audio ? '部分' : '否',
    requestIds(item).join(' '),
  ]);
  return `\ufeff${[headers, ...rows]
    .map((row) => row.map(csvEscape).join(','))
    .join('\r\n')}\r\n`;
}

async function fetchAllFilteredRequests() {
  const all = [];
  let offset = 0;
  let total = requestTotal;
  while (offset < total || total === 0) {
    const params = requestQueryParams(false);
    params.set('limit', String(REQUEST_EXPORT_PAGE_SIZE));
    params.set('offset', String(offset));
    const { data } = await fetchJson(`/api/requests?${params.toString()}`, { method: 'GET' });
    const page = Array.isArray(data.requests) ? data.requests : [];
    total = Number(data.total ?? 0);
    all.push(...page);
    offset += page.length;
    if (page.length === 0 || offset >= total) break;
  }
  return all;
}

async function exportRequests(format) {
  const csvBtn = $('req-export-csv-btn');
  const jsonBtn = $('req-export-json-btn');
  if (requestTotal === 0) {
    toast('当前筛选条件下没有可导出的请求', 'info');
    return;
  }
  csvBtn.disabled = true;
  jsonBtn.disabled = true;
  try {
    const items = await fetchAllFilteredRequests();
    if (items.length === 0) {
      toast('当前筛选条件下没有可导出的请求', 'info');
      return;
    }
    const slug = timestampSlug();
    if (format === 'csv') {
      downloadBlob(
        new Blob([buildRequestsCsv(items)], { type: 'text/csv;charset=utf-8' }),
        `tts-requests-${slug}.csv`,
      );
    } else {
      const payload = {
        exported_at: new Date().toISOString(),
        total: items.length,
        filters: requestFilterPayload(),
        sort: requestFilter.sort,
        order: requestFilter.order,
        grouped: true,
        requests: items,
      };
      downloadBlob(
        new Blob([JSON.stringify(payload, null, 2)], { type: 'application/json;charset=utf-8' }),
        `tts-requests-${slug}.json`,
      );
    }
    toast(`已导出 ${items.length} 条请求（${format.toUpperCase()}）`, 'success');
  } catch (error) {
    toast(error.message, 'error');
  } finally {
    csvBtn.disabled = false;
    jsonBtn.disabled = false;
  }
}

function appendDetailField(parent, label, value) {
  const wrap = document.createElement('div');
  wrap.className = 'min-w-0';
  const dt = document.createElement('dt');
  dt.className = 'text-[10.5px] text-base-content/50';
  dt.textContent = label;
  const dd = document.createElement('dd');
  dd.className = 'mt-0.5 break-words font-mono text-[11.5px] text-base-content/85';
  dd.textContent = value || '-';
  wrap.append(dt, dd);
  parent.appendChild(wrap);
}

function appendDetailTextBox(parent, title, text, emptyText) {
  const section = document.createElement('section');
  const heading = document.createElement('h3');
  heading.className = 'text-[12px] font-semibold text-base-content/80';
  heading.textContent = title;
  const box = document.createElement('div');
  box.className = `mt-1.5 max-h-72 overflow-auto rounded-field border border-base-300 bg-base-200/40 p-2.5 text-[12px] leading-relaxed whitespace-pre-wrap break-words ${
    text ? 'text-base-content/90' : 'text-base-content/40'
  }`;
  box.textContent = text || emptyText;
  section.append(heading, box);
  parent.appendChild(section);
}

function openRequestDetail(item, opener) {
  const panel = $('request-detail-panel');
  const backdrop = $('request-detail-backdrop');
  const body = $('request-detail-body');
  if (!panel || !backdrop || !body) return;
  detailRequestId = String(item.id);
  detailReturnFocus = opener || document.activeElement;
  ensureRequestDetail(item);
  $('request-detail-title').textContent = `请求 ${requestIdLabel(item)} 详情`;
  const startedAt = Number(item.started_at || item.created_at);
  const finishedAt = Number(item.created_at || startedAt);
  const timeText =
    finishedAt > startedAt
      ? `${formatClock(startedAt)} – ${formatClock(finishedAt)}`
      : formatClock(finishedAt);
  $('request-detail-subtitle').textContent =
    `${timeText} · ${item.voice || '-'} · ${(item.format || '-').toUpperCase()}`;
  body.replaceChildren();

  const badges = document.createElement('div');
  badges.className = 'flex flex-wrap items-center gap-1.5';
  badges.appendChild(requestStatusBadge(item, 'badge-sm'));
  const addBadge = (text, className = 'badge-ghost') => {
    const badge = document.createElement('span');
    badge.className = `badge badge-xs max-w-full truncate ${className}`;
    badge.textContent = text;
    badge.title = text;
    badges.appendChild(badge);
  };
  addBadge((item.format || '-').toUpperCase(), 'badge-ghost font-mono');
  if (requestIsSegmented(item)) {
    addBadge(
      `分段 ${requestSegmentProgress(item)}`,
      item.complete ? 'badge-ghost' : 'badge-warning',
    );
  }
  if (item.cache_hit) addBadge('缓存命中', 'badge-success');
  if (item.summary_strategy) addBadge(`摘要: ${item.summary_strategy}`, 'badge-ghost');
  body.appendChild(badges);

  const segmentSection = document.createElement('section');
  segmentSection.className = 'mt-4';
  segmentSection.dataset.requestDetailSegments = String(item.id);
  segmentSection.appendChild(buildRequestSegmentSection(item));
  body.appendChild(segmentSection);

  const audioSection = document.createElement('section');
  audioSection.className = 'mt-4';
  const audioHeading = document.createElement('h3');
  audioHeading.className = 'text-[12px] font-semibold text-base-content/80';
  audioHeading.textContent = 'TTS 音频';
  audioSection.appendChild(audioHeading);
  if (item.has_full_audio) {
    const audioWrap = document.createElement('div');
    audioWrap.className = 'mt-1.5';
    audioWrap.appendChild(buildRequestAudio(item, { mobile: true }));
    audioSection.appendChild(audioWrap);
  } else {
    const empty = document.createElement('div');
    empty.className =
      'mt-1.5 rounded-field border border-dashed border-base-300 px-2.5 py-2 text-[11px] text-base-content/40';
    empty.textContent = item.has_audio
      ? '分段音频不完整，请在下方分段明细中试听各分段音频。'
      : '无音频文件';
    audioSection.appendChild(empty);
  }
  body.appendChild(audioSection);

  const textSections = document.createElement('div');
  textSections.className = 'mt-4 grid gap-3';
  appendDetailTextBox(textSections, '文本原文', item.input_text, '（无原文）');
  appendDetailTextBox(textSections, '播报文本', item.spoken_text, '（未生成播报文本）');
  body.appendChild(textSections);

  if (item.error) {
    const errorSection = document.createElement('section');
    errorSection.className = 'mt-4';
    const errorHeading = document.createElement('h3');
    errorHeading.className = 'text-[12px] font-semibold text-error';
    errorHeading.textContent = '错误信息';
    const errorBox = document.createElement('div');
    errorBox.className =
      'mt-1.5 break-words rounded-field border border-error/30 bg-error/10 px-2.5 py-2 text-[11.5px] leading-relaxed text-error whitespace-pre-wrap';
    errorBox.textContent = item.error;
    errorSection.append(errorHeading, errorBox);
    body.appendChild(errorSection);
  }

  const metaSection = document.createElement('section');
  metaSection.className = 'mt-4';
  const metaHeading = document.createElement('h3');
  metaHeading.className = 'text-[12px] font-semibold text-base-content/80';
  metaHeading.textContent = '合成参数与结果';
  const meta = document.createElement('dl');
  meta.className =
    'mt-1.5 grid grid-cols-2 gap-x-4 gap-y-2.5 rounded-field border border-base-300 bg-base-200/25 p-3 sm:grid-cols-3';
  appendDetailField(
    meta,
    '音色',
    item.voice || '-',
  );
  appendDetailField(meta, '格式', (item.format || '-').toUpperCase());
  appendDetailField(meta, '语速', `${Number(item.speed || 0).toFixed(2)}x`);
  appendDetailField(meta, '状态码', String(item.status ?? '-'));
  appendDetailField(meta, '耗时', `${item.elapsed_ms ?? 0} ms`);
  appendDetailField(
    meta,
    '分段',
    requestIsSegmented(item) ? requestSegmentProgress(item) : '整段',
  );
  if (requestIds(item).length > 1) {
    appendDetailField(meta, '分段记录', `${requestIds(item).length} 条`);
  }
  appendDetailField(meta, '原始字数', String(item.input_chars ?? 0));
  appendDetailField(meta, '播报字数', String(item.spoken_chars ?? 0));
  appendDetailField(meta, '音频大小', `${formatBytes(item.bytes ?? 0)} (${item.bytes ?? 0} B)`);
  appendDetailField(meta, '摘要策略', item.summary_strategy || '-');
  appendDetailField(meta, '缓存命中', item.cache_hit ? '是' : '否');
  if (requestIsSegmented(item) && startedAt < finishedAt) {
    appendDetailField(meta, '开始时间', formatClock(startedAt));
  }
  appendDetailField(meta, '创建时间', formatClock(item.created_at));
  metaSection.append(metaHeading, meta);
  body.appendChild(metaSection);

  backdrop.classList.remove('hidden');
  panel.classList.remove('hidden');
  document.body.classList.add('overflow-hidden');
  $('request-detail-close-btn').focus();
}

function closeRequestDetail() {
  const panel = $('request-detail-panel');
  const backdrop = $('request-detail-backdrop');
  if (!panel || !backdrop) return;
  const wasOpen = !panel.classList.contains('hidden');
  panel.classList.add('hidden');
  backdrop.classList.add('hidden');
  document.body.classList.remove('overflow-hidden');
  detailRequestId = null;
  if (wasOpen && detailReturnFocus && typeof detailReturnFocus.focus === 'function') {
    detailReturnFocus.focus();
  }
  detailReturnFocus = null;
}

function setPreviewLoading(loading) {
  previewing = loading;
  const button = $('preview-btn');
  button.disabled = loading;
  $('preview-spinner').classList.toggle('hidden', !loading);
  $('preview-btn-text').textContent = loading ? '合成中…' : '试听合成';
}

async function previewSpeech() {
  if (previewing || shuttingDown) return;
  const text = $('preview-text').value;
  if (!text.trim()) {
    toast('请输入测试文本', 'error');
    return;
  }
  const speed = Number($('preview-speed').value);
  if (!Number.isFinite(speed) || speed < 0.5 || speed > 2) {
    toast('语速必须在 0.5–2.0 之间', 'error');
    return;
  }
  const engine = $('preview-engine')?.value || 'mili';
  const format = $('preview-format').value;
  const voice = $('preview-voice').value;
  const strategy = $('preview-summary-strategy').value;
  const payload = { text, engine, format, speed };
  if (voice) payload.voice = voice;
  if (strategy) payload.summary_strategy = strategy;

  setPreviewLoading(true);
  const started = performance.now();
  try {
    const response = await fetch('/api/test', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', ...API_HEADER },
      body: JSON.stringify(payload),
      cache: 'no-store',
    });
    if (!response.ok) {
      const raw = await response.text();
      let detail = `合成失败（HTTP ${response.status}）`;
      try {
        const parsed = JSON.parse(raw);
        if (parsed && parsed.detail !== undefined) {
          detail =
            typeof parsed.detail === 'string' ? parsed.detail : JSON.stringify(parsed.detail);
        }
      } catch {
        if (raw.trim()) detail = raw.trim();
      }
      throw new Error(detail);
    }
    const blob = await response.blob();
    if (!blob.size) throw new Error('合成结果为空');
    const actualFormat = response.headers.get('x-audio-format') || format;
    const actualEngine = response.headers.get('x-tts-engine') || engine;
    const actualVoice = response.headers.get('x-tts-voice') || voice || '';
    const spoken = response.headers.get('x-spoken-chars') || '?';

    if (previewUrl) URL.revokeObjectURL(previewUrl);
    previewUrl = URL.createObjectURL(blob);
    const audio = $('preview-audio');
    audio.src = previewUrl;
    audio.classList.remove('hidden');
    audio.play().catch(() => {});

    const download = $('preview-download');
    download.href = previewUrl;
    download.download = `preview.${actualFormat}`;
    download.classList.remove('hidden');

    $('preview-empty').classList.add('hidden');
    $('preview-info').textContent =
      `${actualEngine} · ${actualVoice} · ${actualFormat.toUpperCase()} · 播报 ${spoken} 字 · ` +
      `${formatBytes(blob.size)} · ${Math.round(performance.now() - started)} ms`;
    toast('试听音频已生成', 'success');
    loadRequests(false);
    loadStatus({ quiet: true });
  } catch (error) {
    toast(error.message, 'error');
  } finally {
    setPreviewLoading(false);
  }
}

async function previewText() {
  const text = $('preview-text').value;
  if (!text.trim()) {
    toast('请输入测试文本', 'error');
    return;
  }
  const speed = Number($('preview-speed').value);
  if (!Number.isFinite(speed) || speed < 0.5 || speed > 2) {
    toast('语速必须在 0.5–2.0 之间', 'error');
    return;
  }
  const engine = $('preview-engine')?.value || 'mili';
  const payload = { text, engine, speed };
  const voice = $('preview-voice').value;
  const strategy = $('preview-summary-strategy').value;
  if (voice) payload.voice = voice;
  if (strategy) payload.summary_strategy = strategy;
  const result = $('text-preview-result');
  try {
    const { data } = await fetchJson('/api/text/preview', {
      method: 'POST',
      body: JSON.stringify(payload),
    });
    const segments = Array.isArray(data.segments) ? data.segments : [];
    const lines = [
      `摘要策略: ${data.summary_strategy || '-'} · 引擎: ${data.engine || '-'} · 音色: ${data.voice || '-'} · 语速: ${Number(data.speed || 1).toFixed(2)}x`,
      `原始 ${data.raw_chars ?? 0} 字 → 播报 ${data.spoken_chars ?? 0} 字 · 分段 ${segments.length} 段`,
      '',
      `播报文本:\n${data.spoken_text || ''}`,
      '',
      ...segments.map((segment, index) => `[${index + 1}] ${segment}`),
    ];
    result.textContent = lines.join('\n');
    result.classList.remove('hidden');
  } catch (error) {
    toast(error.message, 'error');
  }
}

function applyMetrics(data) {
  const metrics = data.metrics || {};
  const set = (id, text) => {
    const node = $(id);
    if (node) node.textContent = text;
  };
  set('metric-total', String(metrics.total ?? 0));
  set('metric-succeeded', String(metrics.succeeded ?? 0));
  set('metric-failed', String(metrics.failed ?? 0));
  set('metric-failure-rate', `${((Number(metrics.failure_rate) || 0) * 100).toFixed(1)}%`);
  set('metric-avg', `${(Number(metrics.avg_elapsed_ms) || 0).toFixed(1)} ms`);
  set('metric-max', `${metrics.max_elapsed_ms ?? 0} ms`);
  set('metric-cache-hits', String(metrics.cache_hits ?? 0));
  set('metric-cache-rate', `${((Number(metrics.cache_hit_rate) || 0) * 100).toFixed(1)}%`);
  const cache = data.cache || {};
  const memory = $('diag-memory-cache');
  if (memory) {
    memory.textContent =
      `内存分段缓存：${cache.entries ?? 0} 条 / ${cache.segments ?? 0} 分段 · ${formatBytes(cache.bytes || 0)} / ${formatBytes(cache.max_bytes || 0)} · ` +
      `命中 ${cache.hits ?? 0} · 未命中 ${cache.misses ?? 0} · 预取中 ${cache.inflight ?? 0}`;
  }
  applyCache(cache);
  applyDiskCache(data.disk_cache || {});
  applyStorage(data.storage || {});
}

async function loadMetrics(showError = false) {
  try {
    const { data } = await fetchJson('/api/metrics', { method: 'GET' });
    applyMetrics(data);
    return true;
  } catch (error) {
    if (showError) toast(error.message, 'error');
    return false;
  }
}

function updateLogsControls() {
  const pause = $('logs-pause-btn');
  if (pause) {
    pause.textContent = logsPaused ? '继续' : '暂停';
    pause.setAttribute('aria-pressed', logsPaused ? 'true' : 'false');
    pause.disabled = !logsAutoFollow;
  }
  const auto = $('log-auto-follow');
  if (auto) auto.checked = logsAutoFollow;
}

function appendLogLineContent(container, line) {
  const match = line.match(
    /^(\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}\.\d{3})\s+(\[[A-Z]+\])?\s?(.*)$/,
  );
  if (!match) {
    container.textContent = line;
    return;
  }
  const ts = document.createElement('span');
  ts.className = 'log-ts';
  ts.textContent = match[1];
  container.appendChild(ts);
  container.appendChild(document.createTextNode(' '));
  if (match[2]) {
    const level = document.createElement('span');
    level.className = 'log-level';
    level.textContent = match[2];
    container.appendChild(level);
    container.appendChild(document.createTextNode(' '));
  }
  container.appendChild(document.createTextNode(match[3] || ''));
}

function logLineKind(line) {
  if (line.includes('[ERROR]')) return 'error';
  if (line.includes('[WARN]')) return 'warn';
  return 'info';
}

function renderLogLinesInto(output, lines, keepBottom) {
  if (!output) return;
  const previousScrollTop = output.scrollTop;
  output.replaceChildren();
  if (!lines.length) {
    const empty = document.createElement('div');
    empty.className = 'px-1 py-3 text-center text-base-content/45';
    empty.textContent = '（没有匹配的日志行）';
    output.appendChild(empty);
    return;
  }
  const fragment = document.createDocumentFragment();
  lines.forEach((line, index) => {
    const kind = logLineKind(line);
    const row = document.createElement('div');
    row.className = 'log-line';
    const lineNo = document.createElement('span');
    lineNo.className = 'log-lineno';
    lineNo.textContent = String(index + 1);
    const content = document.createElement('span');
    content.className = `log-content log-${kind}`;
    appendLogLineContent(content, line);
    row.append(lineNo, content);
    fragment.appendChild(row);
  });
  output.appendChild(fragment);
  if (keepBottom) output.scrollTop = output.scrollHeight;
  else output.scrollTop = previousScrollTop;
}

function renderLogLines(lines) {
  renderLogLinesInto($('logs-output'), lines, logsAutoFollow && !logsPaused);
}

function updateDeviceLogsControls() {
  const pause = $('device-logs-pause-btn');
  if (pause) {
    pause.textContent = deviceLogsPaused ? '继续' : '暂停';
    pause.setAttribute('aria-pressed', deviceLogsPaused ? 'true' : 'false');
    pause.disabled = !deviceLogsAutoFollow;
  }
  const auto = $('device-log-auto-follow');
  if (auto) auto.checked = deviceLogsAutoFollow;
}

function renderDeviceLogLines(lines) {
  renderLogLinesInto(
    $('device-logs-output'),
    lines,
    deviceLogsAutoFollow && !deviceLogsPaused,
  );
}

async function loadLogs(showError = false, { auto = false } = {}) {
  if (logsLoading) return false;
  if (auto && (logsPaused || !logsAutoFollow)) return false;
  logsLoading = true;
  const params = new URLSearchParams();
  const rawLines = Number($('log-lines').value);
  const lines = Number.isInteger(rawLines) ? Math.min(2000, Math.max(10, rawLines)) : 200;
  params.set('lines', String(lines));
  const level = $('log-level').value;
  const q = $('log-q').value.trim();
  if (level) params.set('level', level);
  if (q) params.set('q', q);
  const meta = $('logs-meta');
  try {
    const { data } = await fetchJson(`/api/logs?${params.toString()}`, { method: 'GET' });
    const logLines = Array.isArray(data.lines) ? data.lines : [];
    lastLogsText = logLines.join('\n');
    renderLogLines(logLines);
    const mode = logsPaused ? '已暂停自动刷新' : logsAutoFollow ? '自动跟随中' : '手动模式';
    meta.textContent =
      `${mode} · 显示 ${logLines.length} 行 · tts.log ${formatBytes(data.file_bytes || 0)} · ` +
      `tts.log.1 ${formatBytes(data.rotated_bytes || 0)}${data.truncated ? ' · 已截断' : ''}`;
    return true;
  } catch (error) {
    if (showError) toast(error.message, 'error');
    meta.textContent = `加载日志失败：${error.message}`;
    return false;
  } finally {
    logsLoading = false;
  }
}

async function loadDeviceLogs(showError = false, { auto = false } = {}) {
  if (deviceLogsLoading) return false;
  if (auto && (deviceLogsPaused || !deviceLogsAutoFollow)) return false;
  deviceLogsLoading = true;
  const params = new URLSearchParams();
  const rawLines = Number($('device-log-lines').value);
  const lines = Number.isInteger(rawLines) ? Math.min(2000, Math.max(10, rawLines)) : 200;
  params.set('lines', String(lines));
  const level = $('device-log-level').value;
  const q = $('device-log-q').value.trim();
  if (level) params.set('level', level);
  if (q) params.set('q', q);
  const meta = $('device-logs-meta');
  try {
    const { data } = await fetchJson(`/api/device-logs?${params.toString()}`, { method: 'GET' });
    const logLines = Array.isArray(data.lines) ? data.lines : [];
    lastDeviceLogsText = logLines.join('\n');
    renderDeviceLogLines(logLines);
    const mode = deviceLogsPaused
      ? '已暂停自动刷新'
      : deviceLogsAutoFollow
        ? '自动跟随中'
        : '手动模式';
    meta.textContent =
      `${mode} · 显示 ${logLines.length} 行 · device.log ${formatBytes(data.file_bytes || 0)} · ` +
      `device.log.1 ${formatBytes(data.rotated_bytes || 0)}${data.truncated ? ' · 已截断' : ''}`;
    return true;
  } catch (error) {
    if (showError) toast(error.message, 'error');
    meta.textContent = `加载设备日志失败：${error.message}`;
    return false;
  } finally {
    deviceLogsLoading = false;
  }
}

function maybeAutoRefreshLogs() {
  if (shuttingDown || document.hidden || activeTab !== 'diagnostics') return;
  if (logsAutoFollow && !logsPaused && !logsLoading) {
    loadLogs(false, { auto: true });
  }
  if (deviceLogsAutoFollow && !deviceLogsPaused && !deviceLogsLoading) {
    loadDeviceLogs(false, { auto: true });
  }
}

function toggleLogsPaused() {
  if (!logsAutoFollow) return;
  logsPaused = !logsPaused;
  updateLogsControls();
  loadLogs(false);
}

function toggleDeviceLogsPaused() {
  if (!deviceLogsAutoFollow) return;
  deviceLogsPaused = !deviceLogsPaused;
  updateDeviceLogsControls();
  loadDeviceLogs(false);
}

async function copyDeviceLogs() {
  if (!lastDeviceLogsText) {
    toast('当前没有可复制的设备日志', 'info');
    return;
  }
  try {
    await copyText(lastDeviceLogsText);
    toast('设备日志已复制到剪贴板', 'success');
  } catch {
    toast('复制设备日志失败', 'error');
  }
}

function downloadDeviceLogs() {
  if (!lastDeviceLogsText) {
    toast('当前没有可下载的设备日志', 'info');
    return;
  }
  downloadBlob(
    new Blob([`${lastDeviceLogsText}\n`], { type: 'text/plain;charset=utf-8' }),
    `tts-device-log-${timestampSlug()}.txt`,
  );
  toast('设备日志已下载', 'success');
}

async function copyLogs() {
  if (!lastLogsText) {
    toast('当前没有可复制的日志', 'info');
    return;
  }
  try {
    await copyText(lastLogsText);
    toast('日志已复制到剪贴板', 'success');
  } catch {
    toast('复制日志失败', 'error');
  }
}

function downloadLogs() {
  if (!lastLogsText) {
    toast('当前没有可下载的日志', 'info');
    return;
  }
  downloadBlob(
    new Blob([`${lastLogsText}\n`], { type: 'text/plain;charset=utf-8' }),
    `tts-log-${timestampSlug()}.txt`,
  );
  toast('日志已下载', 'success');
}

async function loadDiagnostics(showError = false, withLogs = true) {
  const tasks = [loadMetrics(showError)];
  if (withLogs) {
    tasks.push(loadLogs(showError));
    tasks.push(loadDeviceLogs(showError));
  }
  await Promise.all(tasks);
}

async function onAutostartChange() {
  const toggle = $('autostart-toggle');
  const wanted = toggle.checked;
  toggle.disabled = true;
  try {
    const { data } = await fetchJson('/api/autostart', {
      method: 'POST',
      body: JSON.stringify({ enabled: wanted }),
    });
    applyAutostart(data);
    toast(data.enabled ? '已开启开机自启' : '已关闭开机自启', 'success');
  } catch (error) {
    toggle.checked = !wanted;
    toast(error.message, 'error');
    toggle.disabled = !lastAutostartSupported;
  }
}

async function resetCache() {
  try {
    const { data } = await fetchJson('/api/cache/reset', {
      method: 'POST',
      body: JSON.stringify({}),
    });
    if (data && data.cache) applyCache(data.cache);
    toast('分段缓存已清空', 'success');
    loadStatus({ quiet: true });
  } catch (error) {
    toast(error.message, 'error');
  }
}

async function openDataDir() {
  try {
    await fetchJson('/api/open-data', { method: 'POST', body: JSON.stringify({}) });
    toast('已打开数据目录', 'success');
  } catch (error) {
    toast(error.message, 'error');
  }
}

async function waitForRestart(oldStartedMs) {
  for (let attempt = 0; attempt < 30; attempt += 1) {
    await sleep(1000);
    try {
      const { data } = await fetchJson('/api/status', { method: 'GET' });
      if (data && data.started_ms !== oldStartedMs) {
        toast('服务已重启，正在刷新页面…', 'success');
        window.setTimeout(() => window.location.reload(), 500);
        return;
      }
    } catch {
      // The old process may still be shutting down; keep polling.
    }
  }
  $('restart-btn').disabled = false;
  setPill('error', '未连接');
  toast('等待服务重启超时，请手动刷新页面', 'error');
}

async function restartService() {
  if (shuttingDown) return;
  if (
    !(await confirmAction('确定重启 TTS 服务？页面会短暂断开后自动恢复。', {
      title: '重启服务',
      confirmText: '重启',
      danger: true,
    }))
  ) {
    return;
  }
  const oldStartedMs = lastStartedMs;
  $('restart-btn').disabled = true;
  try {
    await fetchJson('/api/restart', { method: 'POST', body: JSON.stringify({}) });
    setPill('loading', '正在重启…');
    toast('已发送重启请求，等待新实例启动…', 'info');
    await waitForRestart(oldStartedMs);
  } catch (error) {
    $('restart-btn').disabled = false;
    toast(error.message, 'error');
  }
}

function markShutdown() {
  shuttingDown = true;
  if (liveTimer) window.clearInterval(liveTimer);
  liveTimer = null;
  if (logsTimer) window.clearInterval(logsTimer);
  logsTimer = null;
  closeRequestDetail();
  setPill('error', '已退出');
  $('stat-uptime').textContent = '服务已退出';
  $('preview-btn').disabled = true;
  $('save-settings-btn').disabled = true;
  $('cache-reset-btn').disabled = true;
  $('restart-btn').disabled = true;
  $('shutdown-btn').disabled = true;
  $('autostart-toggle').disabled = true;
  $('open-data-btn').disabled = true;
}

async function shutdownService() {
  if (shuttingDown) return;
  if (
    !(await confirmAction(
      '确定退出 TTS 服务？退出后局域网设备将无法合成语音，需要重新启动程序。',
      { title: '退出服务', confirmText: '退出', danger: true },
    ))
  ) {
    return;
  }
  try {
    await fetchJson('/api/shutdown', { method: 'POST', body: JSON.stringify({}) });
    markShutdown();
    toast('服务已退出，可关闭此页面。', 'info');
  } catch (error) {
    toast(error.message, 'error');
  }
}

async function refreshAll(manual = false) {
  if (activeTab === 'settings' && settingsDirty) {
    if (
      !(await confirmAction('运行参数有未保存的修改，刷新会丢失这些修改，确定继续吗？', {
        title: '放弃未保存的修改',
        confirmText: '继续刷新',
        danger: true,
      }))
    ) {
      return;
    }
    if (currentSettings) populateSettingsForm(currentSettings);
    validateSettingsLinkage();
    markSettingsClean();
  }
  if (activeTab === 'coding' && codingDirty) {
    if (
      !(await confirmAction('开发监控有未保存的修改，刷新会丢失这些修改，确定继续吗？', {
        title: '放弃未保存的修改',
        confirmText: '继续刷新',
        danger: true,
      }))
    ) {
      return;
    }
    if (currentSettings) populateCodingForm(currentSettings);
    validateCodingForm();
    markCodingClean();
    resetCodingConfigEditing();
  }
  const spinner = $('status-spinner');
  if (manual) spinner.classList.remove('hidden');
  try {
    const tasks = [loadStatus({ quiet: !manual })];
    if (activeTab === 'requests') tasks.push(loadRequests(manual));
    else if (activeTab === 'preview') tasks.push(loadVoices(manual));
    else if (activeTab === 'settings') tasks.push(loadSettings(manual));
    else if (activeTab === 'coding') {
      tasks.push(loadSettings(manual, { resetGeneral: false, resetCoding: true }));
      tasks.push(loadCodingConfigs(manual));
    } else if (activeTab === 'diagnostics') tasks.push(loadDiagnostics(manual, true));
    if (activeTab === 'device') {
      reloadDeviceAdmin();
      loadDeviceMcpStatus(false);
      loadDeviceBackups(false);
      loadDeviceMusic(false);
      loadDeviceGif(false);
    }
    await Promise.all(tasks);
  } finally {
    if (manual) spinner.classList.add('hidden');
  }
}

async function refreshLive() {
  if (shuttingDown || document.hidden || liveBusy) return;
  liveBusy = true;
  try {
    const tasks = [loadStatus({ quiet: true })];
    if (activeTab === 'requests') tasks.push(loadRequests(false));
    else if (activeTab === 'diagnostics') tasks.push(loadMetrics(false));
    await Promise.allSettled(tasks);
  } finally {
    liveBusy = false;
  }
}

function normalizeDeviceUrl(raw) {
  let value = String(raw || '').trim();
  if (!value) throw new Error('设备地址不能为空');
  if (!/^[a-z][a-z0-9+.-]*:\/\//i.test(value)) value = `http://${value}`;
  let url;
  try {
    url = new URL(value);
  } catch {
    throw new Error('设备地址格式无效，请输入有效的 http:// 或 https:// 地址');
  }
  if (url.protocol !== 'http:' && url.protocol !== 'https:') {
    throw new Error('设备地址仅支持 http:// 或 https://');
  }
  if (!url.hostname) throw new Error('设备地址缺少主机名');
  if (url.username || url.password) throw new Error('设备地址不能包含用户名或密码');
  if (!url.hash || url.hash === '#') url.hash = 'status';
  return url.href;
}

function currentDeviceUrl() {
  const frame = $('device-admin-frame');
  return frame?.dataset.src || readStorage(DEVICE_URL_STORAGE_KEY) || '';
}

function setDeviceLinkTarget(id, target) {
  const link = $(id);
  if (!link) return;
  if (target) {
    link.href = target;
    link.classList.remove('hidden', 'pointer-events-none', 'opacity-50');
    link.removeAttribute('aria-disabled');
    link.removeAttribute('tabindex');
  } else {
    link.removeAttribute('href');
    link.classList.add('hidden', 'pointer-events-none', 'opacity-50');
    link.setAttribute('aria-disabled', 'true');
    link.tabIndex = -1;
  }
}

function clearDeviceAddressUI({ persist = false, warn = true } = {}) {
  if (persist) writeStorage(DEVICE_URL_STORAGE_KEY, null);
  clearDeviceFrameTimer();
  deviceProbeFailedTarget = '';
  const frame = $('device-admin-frame');
  if (frame) {
    delete frame.dataset.src;
    delete frame.dataset.loaded;
    delete frame.dataset.loadedTarget;
    frame.src = 'about:blank';
  }
  for (const id of ['device-admin-link', 'device-open-btn', 'device-fallback-link']) {
    setDeviceLinkTarget(id, '');
  }
  const hostCode = $('device-host-code');
  if (hostCode) hostCode.textContent = '未设置';
  setDeviceConnectionStatus('ghost', '未配置');
  if (warn) {
    showDeviceFrameWarning('请先扫描并选择局域网设备。');
  } else {
    hideDeviceFrameWarning();
  }
}

function setDeviceConnectionStatus(state, text) {
  const badge = $('device-connection-status');
  if (!badge) return;
  const tone =
    state === 'ok'
      ? 'badge-success'
      : state === 'error'
        ? 'badge-error'
        : state === 'loading'
          ? 'badge-warning'
          : 'badge-ghost';
  badge.className = `badge badge-sm ${tone}`;
  badge.textContent = text;
}

function showDeviceFrameWarning(message) {
  const warning = $('device-frame-warning');
  if (!warning) return;
  const text = $('device-frame-warning-text');
  if (text) text.textContent = `${message} `;
  const fallback = $('device-fallback-link');
  if (fallback) fallback.classList.toggle('hidden', !currentDeviceUrl());
  warning.classList.remove('hidden');
}

function hideDeviceFrameWarning() {
  $('device-frame-warning')?.classList.add('hidden');
}

function clearDeviceFrameTimer() {
  if (deviceFrameTimer) {
    window.clearTimeout(deviceFrameTimer);
    deviceFrameTimer = null;
  }
}

function startDeviceFrameTimer(target) {
  clearDeviceFrameTimer();
  deviceFrameTimer = window.setTimeout(() => {
    const frame = $('device-admin-frame');
    if (
      activeTab !== 'device' ||
      currentDeviceUrl() !== target ||
      frame?.dataset.loadedTarget === target
    ) {
      return;
    }
    setDeviceConnectionStatus('error', '加载超时');
    showDeviceFrameWarning(
      `设备页面加载超时（${target}）。请确认设备在线、地址正确，并检查当前页面与设备之间的网络或混合内容限制。`,
    );
  }, 10000);
}

function probeDeviceConnection(target) {
  if (!target) return;
  setDeviceConnectionStatus('loading', '检测连接…');
  let probeUrl = target;
  try {
    const parsed = new URL(target);
    parsed.hash = '';
    probeUrl = parsed.href;
  } catch {
    // Keep the original target; normalization should already have validated it.
  }
  const controller = typeof AbortController === 'function' ? new AbortController() : null;
  const timer = window.setTimeout(() => controller?.abort(), 5000);
  fetch(probeUrl, {
    method: 'GET',
    mode: 'no-cors',
    cache: 'no-store',
    signal: controller?.signal,
  })
    .then(() => {
      if (currentDeviceUrl() !== target || activeTab !== 'device') return;
      if (deviceProbeFailedTarget === target) return;
      const frame = $('device-admin-frame');
      if (frame?.dataset.loadedTarget === target) {
        setDeviceConnectionStatus('ok', '页面已加载');
        hideDeviceFrameWarning();
      } else {
        setDeviceConnectionStatus('ok', '可连接');
      }
    })
    .catch(() => {
      if (currentDeviceUrl() !== target || activeTab !== 'device') return;
      deviceProbeFailedTarget = target;
      setDeviceConnectionStatus('error', '无法连接');
      showDeviceFrameWarning(
        `无法连接设备页面（${target}）。请确认设备在线、地址正确，并检查当前页面与设备之间的网络或混合内容限制。`,
      );
    })
    .finally(() => window.clearTimeout(timer));
}

function requestFrameSource(frame) {
  return frame?.dataset.src || currentDeviceUrl();
}

function applyDeviceUrl(raw, { persist = false, reload = true } = {}) {
  if (!String(raw ?? '').trim()) {
    clearDeviceAddressUI({ persist, warn: true });
    return '';
  }
  const target = normalizeDeviceUrl(raw);
  const frame = $('device-admin-frame');
  if (frame) frame.dataset.src = target;
  const link = $('device-admin-link');
  if (link) link.textContent = target;
  for (const id of ['device-admin-link', 'device-open-btn', 'device-fallback-link']) {
    setDeviceLinkTarget(id, target);
  }
  const hostCode = $('device-host-code');
  if (hostCode) {
    try {
      hostCode.textContent = new URL(target).host;
    } catch {
      hostCode.textContent = target;
    }
  }
  if (persist) writeStorage(DEVICE_URL_STORAGE_KEY, target);
  if (activeTab === 'device') {
    if (activeDeviceSubtab === 'page') {
      if (reload) reloadDeviceAdmin();
      else ensureDeviceAdminFrame();
    } else if (activeDeviceSubtab === 'mcp') {
      loadDeviceMcpStatus(false);
    } else if (activeDeviceSubtab === 'backup') {
      loadDeviceBackups(false);
    } else if (activeDeviceSubtab === 'music') {
      loadDeviceMusic(false);
    } else if (activeDeviceSubtab === 'gif') {
      loadDeviceGif(false);
    }
  }
  return target;
}

function initDeviceAddress() {
  const stored = readStorage(DEVICE_URL_STORAGE_KEY) || '';
  if (!stored) {
    clearDeviceAddressUI({ persist: false, warn: true });
    return;
  }
  try {
    applyDeviceUrl(stored, { persist: false, reload: false });
  } catch {
    clearDeviceAddressUI({ persist: true, warn: true });
  }
}

function setDeviceScanStatus(message, tone = 'info') {
  const node = $('device-scan-status');
  if (!node) return;
  node.textContent = message || '';
  node.className =
    tone === 'error'
      ? 'mt-1.5 break-words text-[11px] leading-relaxed text-error'
      : tone === 'success'
        ? 'mt-1.5 break-words text-[11px] leading-relaxed text-success'
        : 'mt-1.5 break-words text-[11px] leading-relaxed text-base-content/55';
}

async function selectScannedDevice(device) {
  const deviceUrl = String(device?.device_url || '').trim();
  if (!deviceUrl) return;
  let target;
  try {
    target = applyDeviceUrl(deviceUrl, { persist: true, reload: true });
  } catch (error) {
    setDeviceScanStatus(error.message, 'error');
    return;
  }
  setDeviceScanStatus(`已选择 ${target}，正在自动配置设备 TTS 地址…`);
  try {
    const { data } = await fetchJson('/api/device/configure', {
      method: 'POST',
      body: JSON.stringify({ device_url: deviceUrl }),
    });
    const message = data?.message || '设备 TTS 地址已配置';
    const ttsUrl = data?.tts_url ? `（${data.tts_url}）` : '';
    setDeviceScanStatus(`${message}${ttsUrl}`, 'success');
    toast(`设备 TTS 地址已自动配置：${data?.tts_url || target}`, 'success');
  } catch (error) {
    setDeviceScanStatus(`设备已选中，但自动配置 TTS 失败：${error.message}`, 'error');
    toast(`自动配置 TTS 失败：${error.message}`, 'error');
  }
}

function renderDeviceScanResults(devices) {
  const container = $('device-scan-results');
  if (!container) return;
  container.replaceChildren();
  container.classList.remove('hidden');
  if (!devices.length) {
    const empty = document.createElement('p');
    empty.className = 'text-[11px] text-base-content/55';
    empty.textContent = '未发现可用的 ESP-Claw 设备，请确认设备在线或指定正确的内网扫描网段。';
    container.append(empty);
    return;
  }
  for (const device of devices) {
    const item = document.createElement('button');
    item.type = 'button';
    item.className =
      'flex w-full flex-wrap items-center justify-between gap-1.5 rounded-field border border-base-300 bg-base-100 px-2.5 py-2 text-left text-[11px] hover:border-primary/50 hover:bg-primary/5';
    const main = document.createElement('span');
    main.className = 'min-w-0 break-all font-mono';
    main.textContent = `${device.device_url || device.ip || ''} · 固件 ${device.firmware_version || '未知'}`;
    const meta = document.createElement('span');
    meta.className = 'shrink-0 text-base-content/55';
    const elapsed = Number.isFinite(Number(device.elapsed_ms)) ? `${device.elapsed_ms} ms` : '';
    meta.textContent = `${device.runtime_ready ? '就绪' : '未就绪'}${elapsed ? ` · ${elapsed}` : ''}`;
    item.append(main, meta);
    item.addEventListener('click', () => selectScannedDevice(device));
    container.append(item);
  }
}

async function scanLanDevices() {
  const button = $('device-scan-btn');
  if (!button || button.disabled) return;
  const subnet = $('device-scan-subnet')?.value.trim() || '';
  const results = $('device-scan-results');
  if (results) {
    results.replaceChildren();
    results.classList.add('hidden');
  }
  button.disabled = true;
  setDeviceScanStatus('正在扫描局域网设备，请稍候…');
  try {
    const { data } = await fetchJson('/api/devices/scan', {
      method: 'POST',
      body: JSON.stringify(subnet ? { subnet } : {}),
    });
    const devices = Array.isArray(data?.devices) ? data.devices : [];
    const subnets = Array.isArray(data?.subnets) && data.subnets.length
      ? data.subnets.join('、')
      : '当前网段';
    const elapsed = Number.isFinite(Number(data?.elapsed_ms)) ? `，耗时 ${data.elapsed_ms} ms` : '';
    setDeviceScanStatus(
      `已扫描 ${subnets}（${data?.scanned ?? 0} 个地址${elapsed}），发现 ${devices.length} 台设备；点击设备即可应用地址并自动配置 TTS。`,
      devices.length ? 'success' : 'info',
    );
    renderDeviceScanResults(devices);
  } catch (error) {
    setDeviceScanStatus(`扫描失败：${error.message}`, 'error');
    toast(`扫描设备失败：${error.message}`, 'error');
  } finally {
    button.disabled = false;
  }
}

function ensureDeviceAdminFrame() {
  const frame = $('device-admin-frame');
  if (!frame) return;
  const target = requestFrameSource(frame);
  if (!target) {
    setDeviceConnectionStatus('ghost', '未配置');
    showDeviceFrameWarning('请先扫描并选择局域网设备。');
    return;
  }
  if (!frame.dataset.loaded) {
    frame.dataset.loaded = 'true';
    deviceProbeFailedTarget = '';
    setDeviceConnectionStatus('loading', '加载中…');
    frame.src = target;
    startDeviceFrameTimer(target);
    probeDeviceConnection(target);
  }
}

function reloadDeviceAdmin() {
  const frame = $('device-admin-frame');
  if (!frame) return;
  const target = requestFrameSource(frame);
  if (!target) {
    setDeviceConnectionStatus('ghost', '未配置');
    showDeviceFrameWarning('请先扫描并选择局域网设备。');
    return;
  }
  deviceFrameAnchorY = window.scrollY;
  frame.dataset.loaded = 'true';
  delete frame.dataset.loadedTarget;
  deviceProbeFailedTarget = '';
  clearDeviceFrameTimer();
  hideDeviceFrameWarning();
  setDeviceConnectionStatus('loading', '加载中…');
  frame.src = 'about:blank';
  window.setTimeout(() => {
    const currentFrame = $('device-admin-frame');
    if (!currentFrame) return;
    const nextTarget = requestFrameSource(currentFrame);
    currentFrame.src = nextTarget;
    startDeviceFrameTimer(nextTarget);
  }, 80);
  probeDeviceConnection(target);
}

function guardDeviceFrameAutoScroll(frame, attempt = 0) {
  if (deviceFrameScrollGuardTimer) {
    window.clearTimeout(deviceFrameScrollGuardTimer);
    deviceFrameScrollGuardTimer = null;
  }
  if (
    activeTab !== 'device' ||
    activeDeviceSubtab !== 'page' ||
    $('device-admin-frame') !== frame
  ) {
    return;
  }
  if (document.activeElement === frame) {
    frame.blur();
    window.scrollTo({ top: deviceFrameAnchorY });
  }
  if (attempt < 3) {
    deviceFrameScrollGuardTimer = window.setTimeout(() => {
      deviceFrameScrollGuardTimer = null;
      guardDeviceFrameAutoScroll(frame, attempt + 1);
    }, 120);
  }
}

function handleDeviceFrameLoad() {
  const frame = $('device-admin-frame');
  if (!frame || !frame.dataset.loaded || frame.src === 'about:blank') return;
  const target = requestFrameSource(frame);
  if (deviceProbeFailedTarget === target) return;
  clearDeviceFrameTimer();
  frame.dataset.loadedTarget = target;
  setDeviceConnectionStatus('ok', '页面已加载');
  hideDeviceFrameWarning();
  // Cross-origin device pages may autofocus controls on load, which makes the
  // browser scroll the parent page to the iframe and skip cards above it.
  guardDeviceFrameAutoScroll(frame);
}

function handleDeviceFrameError() {
  const frame = $('device-admin-frame');
  if (!frame || !frame.dataset.loaded || frame.src === 'about:blank') return;
  const target = requestFrameSource(frame);
  deviceProbeFailedTarget = target;
  clearDeviceFrameTimer();
  setDeviceConnectionStatus('error', '无法加载');
  showDeviceFrameWarning(
    `无法在页面中加载设备管理地址（${target}）。请确认设备在线，或点击“新窗口打开”。`,
  );
}

function activateDeviceSubtab(name, { focus = false, refresh = true } = {}) {
  if (!DEVICE_SUBTAB_NAMES.includes(name)) name = 'page';
  activeDeviceSubtab = name;
  document.querySelectorAll('#device-subtabs [role="tab"]').forEach((button) => {
    const selected = button.dataset.deviceSubtab === name;
    button.setAttribute('aria-selected', selected ? 'true' : 'false');
    button.tabIndex = selected ? 0 : -1;
    if (selected && focus) button.focus();
  });
  for (const subtab of DEVICE_SUBTAB_NAMES) {
    const panel = $(`device-subtab-${subtab}`);
    if (panel) panel.classList.toggle('hidden', subtab !== name);
  }
  if (activeTab === 'device' && refresh) {
    if (name === 'page') ensureDeviceAdminFrame();
    else if (name === 'mcp') loadDeviceMcpStatus(false);
    else if (name === 'backup') loadDeviceBackups(false);
    else if (name === 'music') loadDeviceMusic(false);
    else if (name === 'gif') loadDeviceGif(false);
  }
  window.scrollTo({ top: 0 });
  return true;
}

function onDeviceSubtabKeydown(event) {
  const button = event.target.closest('#device-subtabs [role="tab"]');
  if (!button) return;
  const index = DEVICE_SUBTAB_NAMES.indexOf(button.dataset.deviceSubtab);
  if (index < 0) return;
  let next = null;
  if (event.key === 'ArrowRight') next = (index + 1) % DEVICE_SUBTAB_NAMES.length;
  else if (event.key === 'ArrowLeft') {
    next = (index - 1 + DEVICE_SUBTAB_NAMES.length) % DEVICE_SUBTAB_NAMES.length;
  } else if (event.key === 'Home') next = 0;
  else if (event.key === 'End') next = DEVICE_SUBTAB_NAMES.length - 1;
  if (next === null) return;
  event.preventDefault();
  activateDeviceSubtab(DEVICE_SUBTAB_NAMES[next], { focus: true });
}

function deviceBaseUrl() {
  const url = new URL(normalizeDeviceUrl(currentDeviceUrl()));
  return url.origin;
}

function setDeviceMcpBadge(tone, text) {
  const badge = $('device-mcp-status-badge');
  if (!badge) return;
  const toneClass =
    tone === 'ok'
      ? 'badge-success'
      : tone === 'error'
        ? 'badge-error'
        : tone === 'warning' || tone === 'loading'
          ? 'badge-warning'
          : 'badge-ghost';
  badge.className = `badge badge-sm ${toneClass}`;
  badge.textContent = text;
}

function setDeviceNotice(id, message, tone = 'info') {
  const node = $(id);
  if (!node) return;
  if (!message) {
    node.classList.add('hidden');
    node.textContent = '';
    return;
  }
  const toneClass =
    tone === 'error'
      ? 'border-error/40 bg-error/10 text-error'
      : tone === 'success'
        ? 'border-success/40 bg-success/10 text-success'
        : tone === 'warning'
          ? 'border-warning/40 bg-warning/10 text-base-content/75'
          : 'border-base-300 bg-base-200/35 text-base-content/75';
  node.className = `rounded-field border px-3 py-2 text-[11px] leading-relaxed ${toneClass}`;
  node.textContent = message;
  node.classList.remove('hidden');
}

function selectedDeviceMcpConfig() {
  return (
    deviceMcpConfigs.find((config) => config.id === deviceMcpSelectedId) ||
    deviceMcpConfigs[0] ||
    null
  );
}

function renderDeviceMcpConfigSelect() {
  const select = $('device-mcp-config-select');
  if (!select) return;
  select.replaceChildren();
  for (const config of deviceMcpConfigs) {
    const option = document.createElement('option');
    option.value = config.id;
    option.textContent = `${config.name || config.id}${config.builtin ? '（内置预设）' : ''}`;
    select.appendChild(option);
  }
  if (deviceMcpConfigs.some((config) => config.id === deviceMcpSelectedId)) {
    select.value = deviceMcpSelectedId;
  }
}

function updateDeviceMcpConfigMeta() {
  const config = selectedDeviceMcpConfig();
  const meta = $('device-mcp-config-meta');
  if (meta) {
    if (!config) {
      meta.textContent = '';
    } else {
      meta.textContent = [
        `ID: ${config.id}`,
        `Skill: ${config.skill_id}`,
        `配置路径: ${config.config_path || '无需配置'}`,
        `验证脚本: ${config.verify?.script || config.entry_script || '-'}`,
        `包文件: ${config.package_files?.length || 0} 个`,
      ].join(' · ');
    }
  }
  const genericPanel = $('device-mcp-generic-panel');
  if (genericPanel) {
    genericPanel.classList.toggle('hidden', !config || !config.config_path);
  }
}

function resetDeviceMcpStatus() {
  for (const id of [
    'device-mcp-skill-doc',
    'device-mcp-script',
    'device-mcp-config-value',
    'device-mcp-modules',
  ]) {
    const node = $(id);
    if (!node) continue;
    node.textContent = '-';
    if (id === 'device-mcp-script') node.title = '';
  }
  setDeviceMcpBadge('ghost', '未检测');
  setDeviceNotice('device-mcp-message', '');
}

async function loadDeviceMcpConfigs(showToast = false) {
  try {
    const { data } = await fetchJson('/api/device/mcp/configs', { method: 'GET' });
    deviceMcpConfigs = Array.isArray(data?.configs) ? data.configs : [];
    if (!deviceMcpConfigs.some((config) => config.id === deviceMcpSelectedId)) {
      deviceMcpSelectedId = deviceMcpConfigs[0]?.id || '';
    }
    renderDeviceMcpConfigSelect();
    updateDeviceMcpConfigMeta();
    updateDeviceMcpControls();
    if (showToast) toast('MCP 配置列表已刷新', 'success');
    return true;
  } catch (error) {
    if (showToast) toast(`读取 MCP 配置列表失败：${error.message}`, 'error');
    return false;
  }
}

function addDeviceMcpPackageRow(path = '', content = '') {
  const wrap = $('device-mcp-package-files');
  if (!wrap) return;
  const row = document.createElement('div');
  row.className = 'rounded-field border border-base-300 bg-base-100 p-2';
  row.dataset.packageRow = '1';
  const head = document.createElement('div');
  head.className = 'flex items-center gap-1.5';
  const pathInput = document.createElement('input');
  pathInput.type = 'text';
  pathInput.className = 'input input-xs min-w-0 flex-1 font-mono';
  pathInput.placeholder = 'SKILL.md 或 scripts/main.lua';
  pathInput.value = path;
  pathInput.spellcheck = false;
  pathInput.dataset.packagePath = '1';
  const remove = document.createElement('button');
  remove.type = 'button';
  remove.className = 'btn btn-ghost btn-error btn-xs';
  remove.textContent = '移除';
  remove.addEventListener('click', () => row.remove());
  head.append(pathInput, remove);
  const contentInput = document.createElement('textarea');
  contentInput.rows = 4;
  contentInput.className = 'textarea textarea-sm mt-1.5 w-full font-mono text-[12px]';
  contentInput.placeholder = '文件内容';
  contentInput.value = content;
  contentInput.spellcheck = false;
  contentInput.dataset.packageContent = '1';
  row.append(head, contentInput);
  wrap.appendChild(row);
}

function closeDeviceMcpEditor() {
  const editor = $('device-mcp-editor');
  if (editor) editor.classList.add('hidden');
  deviceMcpEditorMode = null;
  deviceMcpEditorOriginalId = null;
  const wrap = $('device-mcp-package-files');
  if (wrap) wrap.replaceChildren();
}

function openDeviceMcpEditor(mode, config = null) {
  const editor = $('device-mcp-editor');
  if (!editor) return;
  const isEdit = mode === 'edit' && Boolean(config);
  deviceMcpEditorMode = isEdit ? 'edit' : 'create';
  deviceMcpEditorOriginalId = isEdit ? config.id : null;
  const title = $('device-mcp-form-title');
  if (title) title.textContent = isEdit ? `编辑配置：${config.name || config.id}` : '新建 Skill / MCP 配置';
  const builtinHint = $('device-mcp-form-builtin-hint');
  if (builtinHint) builtinHint.classList.toggle('hidden', !(isEdit && config.builtin));
  const setValue = (id, value) => {
    const node = $(id);
    if (node) node.value = value ?? '';
  };
  setValue('device-mcp-form-name', isEdit ? config.name : '');
  setValue('device-mcp-form-id', isEdit ? config.id : '');
  const idInput = $('device-mcp-form-id');
  if (idInput) {
    idInput.disabled = isEdit;
    idInput.placeholder = isEdit ? '' : '留空自动生成';
  }
  setValue('device-mcp-form-skill-id', isEdit ? config.skill_id : '');
  setValue('device-mcp-form-entry-script', isEdit ? config.entry_script : 'scripts/main.lua');
  setValue('device-mcp-form-doc-path', isEdit ? config.doc_path : 'SKILL.md');
  setValue('device-mcp-form-config-path', isEdit ? config.config_path || '' : '');
  setValue(
    'device-mcp-form-required-modules',
    isEdit ? (config.required_modules || []).join(', ') : 'http, json, storage',
  );
  setValue('device-mcp-form-verify-script', isEdit ? config.verify?.script || '' : '');
  setValue(
    'device-mcp-form-verify-args',
    JSON.stringify(isEdit ? config.verify?.args ?? {} : {}, null, 2),
  );
  setValue(
    'device-mcp-form-verify-timeout',
    String(isEdit ? config.verify?.timeout_ms ?? 30000 : 30000),
  );
  const requireOk = $('device-mcp-form-verify-require-ok');
  if (requireOk) requireOk.checked = Boolean(isEdit ? config.verify?.require_ok : false);
  setValue('device-mcp-form-verify-message', isEdit ? config.verify?.message || '' : '');
  const wrap = $('device-mcp-package-files');
  if (wrap) {
    wrap.replaceChildren();
    if (isEdit && Array.isArray(config.package_files) && config.package_files.length) {
      for (const file of config.package_files) {
        addDeviceMcpPackageRow(file.path || '', file.content || '');
      }
    } else if (isEdit) {
      addDeviceMcpPackageRow('SKILL.md', '');
    } else {
      addDeviceMcpPackageRow('SKILL.md', '# New Skill\n');
      addDeviceMcpPackageRow('scripts/main.lua', 'return { ok = true }\n');
    }
  }
  editor.classList.remove('hidden');
  editor.scrollIntoView({ block: 'nearest' });
}

function selectDeviceMcpConfig(id) {
  if (!deviceMcpConfigs.some((config) => config.id === id)) return;
  deviceMcpSelectedId = id;
  renderDeviceMcpConfigSelect();
  updateDeviceMcpConfigMeta();
  resetDeviceMcpStatus();
  closeDeviceMcpEditor();
  updateDeviceMcpControls();
  if (activeTab === 'device' && activeDeviceSubtab === 'mcp') loadDeviceMcpStatus(false);
}

async function saveDeviceMcpConfig() {
  if (deviceMcpBusy) return;
  const mode = deviceMcpEditorMode || 'create';
  const name = ($('device-mcp-form-name')?.value || '').trim();
  if (!name) {
    toast('请填写配置名称', 'error');
    return;
  }
  const skillId = ($('device-mcp-form-skill-id')?.value || '').trim();
  if (!skillId) {
    toast('请填写 Skill ID', 'error');
    return;
  }
  let verifyArgs;
  try {
    verifyArgs = JSON.parse(($('device-mcp-form-verify-args')?.value || '{}').trim() || '{}');
  } catch (error) {
    toast(`验证参数不是有效 JSON：${error.message}`, 'error');
    return;
  }
  if (!verifyArgs || typeof verifyArgs !== 'object' || Array.isArray(verifyArgs)) {
    toast('验证参数必须是 JSON 对象', 'error');
    return;
  }
  const timeout =
    Number(($('device-mcp-form-verify-timeout')?.value || '30000').trim()) || 30000;
  const packageFiles = [];
  for (const row of document.querySelectorAll('#device-mcp-package-files [data-package-row]')) {
    const path = row.querySelector('[data-package-path]')?.value.trim() || '';
    const content = row.querySelector('[data-package-content]')?.value || '';
    if (!path && !content) continue;
    packageFiles.push({ path, content });
  }
  if (!packageFiles.length) {
    toast('至少添加一个 Skill 包文件', 'error');
    return;
  }
  const requiredModules = ($('device-mcp-form-required-modules')?.value || '')
    .split(',')
    .map((item) => item.trim())
    .filter(Boolean);
  const payload = {
    name,
    skill_id: skillId,
    entry_script: ($('device-mcp-form-entry-script')?.value || '').trim(),
    doc_path: ($('device-mcp-form-doc-path')?.value || '').trim(),
    config_path: ($('device-mcp-form-config-path')?.value || '').trim(),
    required_modules: requiredModules,
    package_files: packageFiles,
    verify: {
      script: ($('device-mcp-form-verify-script')?.value || '').trim(),
      args: verifyArgs,
      timeout_ms: timeout,
      require_ok: Boolean($('device-mcp-form-verify-require-ok')?.checked),
      message: ($('device-mcp-form-verify-message')?.value || '').trim(),
    },
  };
  const idValue = ($('device-mcp-form-id')?.value || '').trim();
  if (mode === 'create' && idValue) payload.id = idValue;
  const isEdit = mode === 'edit';
  const targetId = deviceMcpEditorOriginalId || selectedDeviceMcpConfig()?.id;
  const url = isEdit
    ? `/api/device/mcp/configs/${encodeURIComponent(targetId)}`
    : '/api/device/mcp/configs';
  deviceMcpBusy = true;
  updateDeviceMcpControls();
  let savedOk = false;
  try {
    const { data } = await fetchJson(url, {
      method: isEdit ? 'PUT' : 'POST',
      body: JSON.stringify(payload),
    });
    const saved = data?.config;
    if (saved) {
      const index = deviceMcpConfigs.findIndex((config) => config.id === saved.id);
      if (index >= 0) deviceMcpConfigs[index] = saved;
      else deviceMcpConfigs.push(saved);
      deviceMcpSelectedId = saved.id;
    }
    renderDeviceMcpConfigSelect();
    updateDeviceMcpConfigMeta();
    closeDeviceMcpEditor();
    resetDeviceMcpStatus();
    toast(isEdit ? 'MCP 配置已更新' : 'MCP 配置已创建', 'success');
    savedOk = true;
  } catch (error) {
    toast(`保存配置失败：${error.message}`, 'error');
  } finally {
    deviceMcpBusy = false;
    updateDeviceMcpControls();
  }
  if (savedOk && activeTab === 'device') loadDeviceMcpStatus(false);
}

async function deleteDeviceMcpConfig() {
  if (deviceMcpBusy) return;
  const config = selectedDeviceMcpConfig();
  if (!config) return;
  if (config.builtin) {
    toast('内置 MCP 预设不能删除', 'error');
    return;
  }
  if (
    !(await confirmAction(`删除 MCP 配置 “${config.name || config.id}”？`, {
      title: '删除 MCP 配置',
      confirmText: '删除',
      danger: true,
    }))
  ) {
    return;
  }
  deviceMcpBusy = true;
  updateDeviceMcpControls();
  let deletedOk = false;
  try {
    await fetchJson(`/api/device/mcp/configs/${encodeURIComponent(config.id)}`, {
      method: 'DELETE',
    });
    deviceMcpConfigs = deviceMcpConfigs.filter((item) => item.id !== config.id);
    deviceMcpSelectedId = deviceMcpConfigs[0]?.id || '';
    if (deviceMcpEditorOriginalId === config.id) closeDeviceMcpEditor();
    renderDeviceMcpConfigSelect();
    updateDeviceMcpConfigMeta();
    resetDeviceMcpStatus();
    toast('MCP 配置已删除', 'success');
    deletedOk = true;
  } catch (error) {
    toast(`删除配置失败：${error.message}`, 'error');
  } finally {
    deviceMcpBusy = false;
    updateDeviceMcpControls();
  }
  if (deletedOk && activeTab === 'device') loadDeviceMcpStatus(false);
}

function updateDeviceMcpControls() {
  const disabled = deviceMcpLoading || deviceMcpBusy;
  for (const id of ['device-mcp-refresh-btn', 'device-mcp-deploy-btn', 'device-mcp-verify-btn']) {
    const button = $(id);
    if (button) button.disabled = disabled;
  }
  const config = selectedDeviceMcpConfig();
  const select = $('device-mcp-config-select');
  if (select) select.disabled = disabled || !deviceMcpConfigs.length;
  const newButton = $('device-mcp-new-btn');
  if (newButton) newButton.disabled = deviceMcpBusy;
  const editButton = $('device-mcp-edit-btn');
  if (editButton) editButton.disabled = disabled || !config;
  const deleteButton = $('device-mcp-delete-btn');
  if (deleteButton) deleteButton.disabled = disabled || !config || Boolean(config.builtin);
  const saveButton = $('device-mcp-save-btn');
  if (saveButton) saveButton.disabled = deviceMcpBusy;
}

function renderDeviceMcpStatus(data, config = selectedDeviceMcpConfig()) {
  const skillDocText = data?.skill_doc_present ? '已安装' : '未安装';
  let scriptText = '未安装';
  const scriptValid = Boolean(data?.script_valid);
  if (data?.script_present) scriptText = scriptValid ? '校验通过' : '校验失败';
  const configPathRequired = Boolean(config?.config_path);
  const configText = !configPathRequired
    ? '无需配置'
    : data?.config_present
      ? `已配置${data.config_bytes ? ` (${formatBytes(data.config_bytes)})` : ''}`
      : '未配置';
  const requiredModules =
    Array.isArray(config?.required_modules) && config.required_modules.length
      ? config.required_modules
      : ['http', 'json', 'storage'];
  const docNode = $('device-mcp-skill-doc');
  const scriptNode = $('device-mcp-script');
  const configValueNode = $('device-mcp-config-value');
  const modulesNode = $('device-mcp-modules');
  if (docNode) docNode.textContent = skillDocText;
  if (scriptNode) {
    scriptNode.textContent = scriptText;
    scriptNode.title = data?.script_error || '';
  }
  if (configValueNode) configValueNode.textContent = configText;
  if (modulesNode) {
    modulesNode.replaceChildren();
    for (const name of requiredModules) {
      const ok = Boolean(data?.[`${name}_module`]);
      const item = document.createElement('span');
      item.className = 'whitespace-nowrap';
      item.append(document.createTextNode(`${name} `));
      const mark = document.createElement('span');
      mark.className = ok ? 'text-success' : 'text-error';
      mark.textContent = ok ? '✓' : '✗';
      item.append(mark);
      modulesNode.append(item);
    }
  }

  const modulesOk = data?.required_modules_ok !== false;
  const ready = Boolean(
    data?.skill_doc_present && data?.script_present && scriptValid && modulesOk,
  );
  if (ready) {
    setDeviceMcpBadge(
      'ok',
      !configPathRequired
        ? '已就绪（免配置）'
        : data?.config_present
          ? '已就绪（含配置）'
          : '已就绪（未配配置）',
    );
  } else if (!data?.skill_doc_present && !data?.script_present) {
    setDeviceMcpBadge('ghost', '未部署');
  } else {
    setDeviceMcpBadge('warning', '需要处理');
  }
  const missingModules = Array.isArray(data?.missing_modules)
    ? data.missing_modules.filter(Boolean)
    : requiredModules.filter((name) => !data?.[`${name}_module`]);
  if (missingModules.length > 0) {
    setDeviceNotice(
      'device-mcp-message',
      `设备固件缺少所需模块：${missingModules.join('、')}，无法发布该 Skill。`,
      'warning',
    );
  } else if (data?.script_present && !scriptValid) {
    setDeviceNotice(
      'device-mcp-message',
      `脚本校验失败：${data?.script_error || '未知错误'}`,
      'error',
    );
  } else {
    setDeviceNotice('device-mcp-message', '');
  }
}

function renderDeviceMcpError(message) {
  setDeviceMcpBadge('error', '不可用');
  for (const id of [
    'device-mcp-skill-doc',
    'device-mcp-script',
    'device-mcp-config-value',
    'device-mcp-modules',
  ]) {
    const node = $(id);
    if (!node) continue;
    node.textContent = '-';
    if (id === 'device-mcp-script') node.title = '';
  }
  setDeviceNotice('device-mcp-message', message, 'error');
}

async function loadDeviceMcpStatus(showToast = false) {
  if (deviceMcpBusy) return;
  if (!deviceMcpConfigs.length && !(await loadDeviceMcpConfigs(false))) {
    renderDeviceMcpError('读取 MCP 配置列表失败');
    if (showToast) toast('读取 MCP 配置列表失败', 'error');
    return;
  }
  const config = selectedDeviceMcpConfig();
  if (!config) {
    renderDeviceMcpError('尚未选择 MCP 配置');
    return;
  }
  let base;
  try {
    base = deviceBaseUrl();
  } catch (error) {
    renderDeviceMcpError(error.message);
    return;
  }
  const seq = ++deviceMcpStatusSeq;
  deviceMcpLoading = true;
  updateDeviceMcpControls();
  setDeviceMcpBadge('loading', '检测中…');
  try {
    const { data } = await fetchJson(
      `/api/device/mcp/configs/${encodeURIComponent(config.id)}/status?device_url=${encodeURIComponent(base)}`,
      { method: 'GET' },
    );
    if (seq !== deviceMcpStatusSeq) return;
    renderDeviceMcpStatus(data, config);
    if (showToast) toast(`${config.name || config.id} 状态已刷新`, 'success');
  } catch (error) {
    if (seq !== deviceMcpStatusSeq) return;
    renderDeviceMcpError(error.message);
    if (showToast) {
      toast(`读取 ${config.name || config.id} 状态失败：${error.message}`, 'error');
    }
  } finally {
    if (seq === deviceMcpStatusSeq) {
      deviceMcpLoading = false;
      updateDeviceMcpControls();
    }
  }
}

async function deployDeviceMcp() {
  if (deviceMcpBusy || deviceMcpLoading) return;
  const config = selectedDeviceMcpConfig();
  if (!config) {
    toast('请先选择 MCP 配置', 'error');
    return;
  }
  let base;
  try {
    base = deviceBaseUrl();
  } catch (error) {
    toast(error.message, 'error');
    return;
  }
  let configPayload = null;
  if (config.config_path) {
    const jsonInput = $('device-mcp-config-json');
    const raw = jsonInput?.value.trim() || '';
    if (raw) {
      try {
        configPayload = JSON.parse(raw);
      } catch (error) {
        toast(`设备配置不是有效 JSON：${error.message}`, 'error');
        return;
      }
      if (configPayload === null) {
        toast('设备配置不能为 null', 'error');
        return;
      }
    }
  }
  const behaviorText = !config.config_path
    ? '（无需设备配置）'
    : configPayload
      ? '并更新设备配置'
      : '（保留设备现有配置）';
  const confirmed = await confirmAction(
    `将部署 / 更新设备 ${base} 上的 ${config.name || config.id}（Skill: ${config.skill_id}）${behaviorText}，确定继续？`,
    { title: '部署 Skill', confirmText: '部署' },
  );
  if (!confirmed) return;
  // Clear secret inputs immediately after confirmation and before sending.
  if (configPayload !== null) {
    const node = $('device-mcp-config-json');
    if (node) node.value = '';
  }
  const payload = { device_url: base };
  if (configPayload !== null) payload.config = configPayload;
  deviceMcpBusy = true;
  deviceMcpStatusSeq += 1;
  deviceMcpLoading = false;
  updateDeviceMcpControls();
  setDeviceMcpBadge('loading', '部署中…');
  setDeviceNotice(
    'device-mcp-message',
    '正在上传 Skill 包并发布，请稍候…',
    'info',
  );
  let deployed = false;
  try {
    const { data } = await fetchJson(
      `/api/device/mcp/configs/${encodeURIComponent(config.id)}/deploy`,
      {
        method: 'POST',
        body: JSON.stringify(payload),
      },
    );
    deployed = true;
    setDeviceMcpBadge(
      'ok',
      !config.config_path
        ? '已就绪（免配置）'
        : data?.config_present
          ? '已就绪（含配置）'
          : '已就绪（未配配置）',
    );
    const updatedText = !config.config_path
      ? '无需设备配置'
      : data?.config_updated
        ? '设备配置已更新'
        : '保留设备现有配置';
    setDeviceNotice(
      'device-mcp-message',
      `已部署 ${data?.skill_id || config.skill_id}（${data?.uploaded_bytes ?? 0} 字节），${updatedText}。`,
      'success',
    );
    toast('Skill 部署完成', 'success');
  } catch (error) {
    setDeviceMcpBadge('error', '部署失败');
    setDeviceNotice('device-mcp-message', error.message, 'error');
    toast(`部署失败：${error.message}`, 'error');
  } finally {
    deviceMcpBusy = false;
    updateDeviceMcpControls();
  }
  if (deployed) loadDeviceMcpStatus(false);
}

async function verifyDeviceMcp() {
  if (deviceMcpBusy || deviceMcpLoading) return;
  const config = selectedDeviceMcpConfig();
  if (!config) {
    toast('请先选择 MCP 配置', 'error');
    return;
  }
  let base;
  try {
    base = deviceBaseUrl();
  } catch (error) {
    toast(error.message, 'error');
    return;
  }
  deviceMcpBusy = true;
  deviceMcpStatusSeq += 1;
  deviceMcpLoading = false;
  updateDeviceMcpControls();
  setDeviceMcpBadge('loading', '验证中…');
  setDeviceNotice(
    'device-mcp-message',
    `正在执行验证脚本 ${config.verify?.script || config.entry_script || ''}…`,
    'info',
  );
  try {
    const { data } = await fetchJson(
      `/api/device/mcp/configs/${encodeURIComponent(config.id)}/verify`,
      {
        method: 'POST',
        body: JSON.stringify({ device_url: base }),
      },
    );
    setDeviceMcpBadge('ok', '验证通过');
    setDeviceNotice(
      'device-mcp-message',
      data?.message ? `验证通过：${data.message}` : '验证脚本调用成功。',
      'success',
    );
    toast(`${config.name || config.id} 验证通过`, 'success');
  } catch (error) {
    setDeviceMcpBadge('error', '验证失败');
    setDeviceNotice('device-mcp-message', error.message, 'error');
    toast(`验证失败：${error.message}`, 'error');
  } finally {
    deviceMcpBusy = false;
    updateDeviceMcpControls();
  }
}

function setDeviceBackupBadge(tone, text) {
  const badge = $('device-backup-status-badge');
  if (!badge) return;
  const toneClass =
    tone === 'ok'
      ? 'badge-success'
      : tone === 'error'
        ? 'badge-error'
        : tone === 'warning' || tone === 'loading'
          ? 'badge-warning'
          : 'badge-ghost';
  badge.className = `badge badge-sm ${toneClass}`;
  badge.textContent = text;
}

function updateDeviceBackupControls() {
  const refresh = $('device-backup-refresh-btn');
  const start = $('device-backup-start-btn');
  const running =
    deviceBackupActionBusy || deviceBackups.some((job) => job.status === 'running');
  if (refresh) refresh.disabled = deviceBackupLoading;
  if (start) {
    start.disabled = running;
    start.textContent = running ? '备份中…' : '开始备份';
  }
}

function updateDeviceBackupProgress(job) {
  const box = $('device-backup-progress');
  if (!box) return;
  if (!job) {
    box.classList.add('hidden');
    box.textContent = '';
    setDeviceBackupBadge('ghost', '空闲');
    return;
  }
  box.classList.remove('hidden');
  if (job.status === 'running') {
    const phaseText =
      { listing: '扫描目录', downloading: '下载文件', packaging: '打包 ZIP' }[job.phase] ||
      job.phase ||
      '处理中';
    const currentPath = job.current_path ? ` · 当前 ${job.current_path}` : '';
    box.textContent = `任务 ${job.id} · ${phaseText} · 目录 ${job.directories ?? 0} · 文件 ${
      job.files_downloaded ?? 0
    } · ${formatBytes(job.bytes_downloaded ?? 0)}${currentPath}`;
    setDeviceBackupBadge('loading', '备份中');
  } else if (job.status === 'completed') {
    box.textContent = `任务 ${job.id} 已完成：${job.file_count ?? 0} 个文件 · ${formatBytes(
      job.total_bytes ?? 0,
    )} → ZIP ${formatBytes(job.archive_bytes ?? 0)}${
      job.skipped_count ? ` · 跳过 ${job.skipped_count} 项` : ''
    }`;
    setDeviceBackupBadge('ok', '完成');
  } else if (job.status === 'failed') {
    box.textContent = `任务 ${job.id} 失败：${job.error || '未知错误'}`;
    setDeviceBackupBadge('error', '失败');
  } else {
    box.classList.add('hidden');
    box.textContent = '';
  }
}

function renderDeviceBackups() {
  const wrap = $('device-backup-list');
  if (!wrap) return;
  wrap.replaceChildren();
  if (!deviceBackups.length) {
    const empty = document.createElement('p');
    empty.className = 'text-[11px] text-base-content/50';
    empty.textContent = '暂无备份记录';
    wrap.appendChild(empty);
    return;
  }
  for (const job of deviceBackups) {
    const row = document.createElement('div');
    row.className =
      'flex flex-col gap-1.5 rounded-field border border-base-300 bg-base-200/25 px-2.5 py-2 sm:flex-row sm:items-center sm:justify-between';
    row.dataset.backupId = job.id;

    const info = document.createElement('div');
    info.className = 'min-w-0 text-[11px] leading-relaxed';
    const title = document.createElement('div');
    title.className = 'flex flex-wrap items-center gap-1.5';
    const time = document.createElement('span');
    time.className = 'font-medium text-base-content/80';
    time.textContent = formatClock(job.started_at);
    const badge = document.createElement('span');
    const statusText =
      job.status === 'completed' ? '完成' : job.status === 'failed' ? '失败' : '进行中';
    badge.className = `badge badge-xs ${
      job.status === 'completed'
        ? 'badge-success'
        : job.status === 'failed'
          ? 'badge-error'
          : 'badge-warning'
    }`;
    badge.textContent = statusText;
    title.append(time, badge);

    const detail = document.createElement('div');
    detail.className = 'break-all font-mono text-base-content/60';
    if (job.status === 'completed') {
      detail.textContent = `${job.device_url || '-'} · ${job.file_count ?? 0} 文件 · ${formatBytes(
        job.total_bytes ?? 0,
      )} → ${formatBytes(job.archive_bytes ?? 0)}${
        job.skipped_count ? ` · 跳过 ${job.skipped_count} 项` : ''
      }`;
    } else if (job.status === 'failed') {
      detail.textContent = `${job.device_url || '-'} · ${job.error || '失败'}`;
    } else {
      detail.textContent = `${job.device_url || '-'} · 进行中`;
    }
    info.append(title, detail);

    const actions = document.createElement('div');
    actions.className = 'flex shrink-0 items-center gap-1';
    if (job.status === 'completed') {
      const download = document.createElement('a');
      download.className = 'btn btn-ghost btn-xs';
      download.href = `/api/device/backups/${encodeURIComponent(job.id)}/download`;
      download.download = `device-backup-${job.id}.zip`;
      download.textContent = '下载 ZIP';
      actions.appendChild(download);
    }
    if (job.status !== 'running') {
      const remove = document.createElement('button');
      remove.type = 'button';
      remove.className = 'btn btn-ghost btn-error btn-xs';
      remove.textContent = '删除';
      remove.addEventListener('click', () => deleteDeviceBackup(job));
      actions.appendChild(remove);
    }
    row.append(info, actions);
    wrap.appendChild(row);
  }
}

function stopDeviceBackupPolling() {
  if (deviceBackupPollTimer) {
    window.clearTimeout(deviceBackupPollTimer);
    deviceBackupPollTimer = null;
  }
}

function pollDeviceBackup(id, delay = 1000) {
  stopDeviceBackupPolling();
  deviceBackupActiveId = id;
  deviceBackupPollTimer = window.setTimeout(() => {
    deviceBackupPollTimer = null;
    if (shuttingDown || activeTab !== 'device') return;
    pollDeviceBackupOnce(id);
  }, delay);
}

async function pollDeviceBackupOnce(id) {
  try {
    const { data: job } = await fetchJson(
      `/api/device/backups/jobs/${encodeURIComponent(id)}`,
      { method: 'GET' },
    );
    if (activeTab !== 'device' || deviceBackupActiveId !== id) return;
    const index = deviceBackups.findIndex((item) => item.id === job.id);
    if (index >= 0) deviceBackups[index] = job;
    else deviceBackups.unshift(job);
    renderDeviceBackups();
    updateDeviceBackupProgress(job);
    updateDeviceBackupControls();
    if (job.status === 'running') {
      pollDeviceBackup(job.id, 1200);
      return;
    }
    deviceBackupActiveId = null;
    await loadDeviceBackups(false);
    if (job.status === 'completed') toast('设备数据备份完成', 'success');
    else if (job.status === 'failed') toast(`设备备份失败：${job.error || '未知错误'}`, 'error');
  } catch (error) {
    if (activeTab !== 'device') return;
    deviceBackupActiveId = null;
    updateDeviceBackupProgress(null);
    updateDeviceBackupControls();
    await loadDeviceBackups(false);
    toast(`查询备份进度失败：${error.message}`, 'error');
  }
}

function syncDeviceBackupRuntime() {
  const running = deviceBackups.find((job) => job.status === 'running');
  updateDeviceBackupControls();
  if (running) {
    updateDeviceBackupProgress(running);
    pollDeviceBackup(running.id, 1000);
    return;
  }
  stopDeviceBackupPolling();
  deviceBackupActiveId = null;
  updateDeviceBackupProgress(deviceBackups[0] || null);
}

async function loadDeviceBackups(showToast = false) {
  if (deviceBackupLoading) return;
  deviceBackupLoading = true;
  updateDeviceBackupControls();
  try {
    const { data } = await fetchJson('/api/device/backups', { method: 'GET' });
    deviceBackups = Array.isArray(data?.backups) ? data.backups : [];
    renderDeviceBackups();
    syncDeviceBackupRuntime();
    if (showToast) toast('备份列表已刷新', 'success');
  } catch (error) {
    const wrap = $('device-backup-list');
    if (wrap) {
      wrap.replaceChildren();
      const message = document.createElement('p');
      message.className = 'text-[11px] text-error';
      message.textContent = `加载备份列表失败：${error.message}`;
      wrap.appendChild(message);
    }
    if (showToast) toast(`加载备份列表失败：${error.message}`, 'error');
  } finally {
    deviceBackupLoading = false;
    updateDeviceBackupControls();
  }
}

async function startDeviceBackup() {
  if (deviceBackupActionBusy) return;
  let base;
  try {
    base = deviceBaseUrl();
  } catch (error) {
    toast(error.message, 'error');
    return;
  }
  const raw = $('device-backup-exclude-input')?.value || '';
  const exclude = raw
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter(Boolean);
  if (
    !(await confirmAction(
      `开始备份设备 ${base} 的数据区？\n设备凭据文件与所有 MCP 配置路径将始终排除，备份完成前请勿关闭服务。`,
      { title: '开始设备备份', confirmText: '开始备份' },
    ))
  ) {
    return;
  }
  deviceBackupActionBusy = true;
  updateDeviceBackupControls();
  try {
    const { data: job } = await fetchJson('/api/device/backups', {
      method: 'POST',
      body: JSON.stringify({ device_url: base, exclude }),
    });
    deviceBackupActiveId = job.id;
    deviceBackups = [job, ...deviceBackups.filter((item) => item.id !== job.id)].sort(
      (left, right) => (right.started_at || 0) - (left.started_at || 0),
    );
    renderDeviceBackups();
    updateDeviceBackupProgress(job);
    pollDeviceBackup(job.id, 500);
    toast('设备数据备份任务已开始', 'info');
  } catch (error) {
    toast(`启动备份失败：${error.message}`, 'error');
    await loadDeviceBackups(false);
  } finally {
    deviceBackupActionBusy = false;
    updateDeviceBackupControls();
  }
}

async function deleteDeviceBackup(job) {
  if (
    !(await confirmAction(`删除备份 ${job.id}？此操作不可恢复。`, {
      title: '删除备份',
      confirmText: '删除',
      danger: true,
    }))
  ) {
    return;
  }
  try {
    await fetchJson(`/api/device/backups/${encodeURIComponent(job.id)}`, {
      method: 'DELETE',
    });
    if (deviceBackupActiveId === job.id) {
      stopDeviceBackupPolling();
      deviceBackupActiveId = null;
    }
    deviceBackups = deviceBackups.filter((item) => item.id !== job.id);
    renderDeviceBackups();
    updateDeviceBackupProgress(deviceBackups[0] || null);
    updateDeviceBackupControls();
    toast('备份已删除', 'success');
  } catch (error) {
    toast(`删除备份失败：${error.message}`, 'error');
  }
}

function setDeviceMusicBadge(tone, text) {
  const badge = $('device-music-status-badge');
  if (!badge) return;
  const toneClass =
    tone === 'ok'
      ? 'badge-success'
      : tone === 'error'
        ? 'badge-error'
        : tone === 'warning' || tone === 'loading'
          ? 'badge-warning'
          : 'badge-ghost';
  badge.className = `badge badge-sm ${toneClass}`;
  badge.textContent = text;
}

function setDeviceMusicStorage(totalBytes, freeBytes) {
  const text = $('device-music-storage');
  const bar = $('device-music-storage-bar');
  const total = Number(totalBytes) || 0;
  const free = Number(freeBytes) || 0;
  if (!text || !bar) return;
  if (!total) {
    text.textContent = '设备存储：设备未上报容量信息';
    bar.value = 0;
    bar.title = '';
    return;
  }
  const clampedFree = Math.max(0, Math.min(free, total));
  const used = total - clampedFree;
  const percent = Math.min(100, Math.max(0, Math.round((used / total) * 100)));
  text.textContent = `设备存储：可用 ${formatBytes(clampedFree)} / 共 ${formatBytes(total)}（已用 ${percent}%）`;
  bar.value = percent;
  bar.title = `可用 ${formatBytes(clampedFree)} / 共 ${formatBytes(total)}`;
}

function updateDeviceMusicControls() {
  const uploading = deviceMusicUploading;
  const pick = $('device-music-pick-btn');
  const upload = $('device-music-upload-btn');
  const refresh = $('device-music-refresh-btn');
  const input = $('device-music-file-input');
  if (pick) pick.disabled = uploading;
  if (input) input.disabled = uploading;
  if (upload) {
    upload.disabled = uploading || !deviceMusicPending.length;
    upload.textContent = uploading ? '上传中…' : '开始上传';
  }
  if (refresh) refresh.disabled = uploading || deviceMusicLoading;
  const selection = $('device-music-selection');
  if (selection) {
    if (uploading) {
      selection.textContent = '正在上传所选文件…';
    } else if (deviceMusicPending.length) {
      const total = deviceMusicPending.reduce(
        (sum, file) => sum + (Number(file.size) || 0),
        0,
      );
      selection.textContent = `已选择 ${deviceMusicPending.length} 个文件 · ${formatBytes(total)}`;
    } else {
      selection.textContent = '未选择文件';
    }
  }
}

function onDeviceMusicFilesSelected(event) {
  const input = event.target;
  const files = Array.from(input?.files || []);
  if (input) input.value = '';
  if (!files.length) return;
  const valid = [];
  let rejected = 0;
  for (const file of files) {
    const name = String(file.name || '');
    if (!/\.mp3$/i.test(name) || !file.size || file.size > MAX_DEVICE_MUSIC_BYTES) {
      rejected += 1;
      continue;
    }
    valid.push(file);
  }
  deviceMusicPending = valid;
  updateDeviceMusicControls();
  if (rejected) {
    setDeviceNotice(
      'device-music-message',
      `已忽略 ${rejected} 个无效文件（仅支持不超过 64 MiB 的 .mp3）${valid.length ? `，有效 ${valid.length} 个` : ''}。`,
      'warning',
    );
  } else if (valid.length) {
    setDeviceNotice(
      'device-music-message',
      `已选择 ${valid.length} 个 MP3 文件，点击“开始上传”后依次上传。`,
    );
  } else {
    setDeviceNotice('device-music-message', '');
  }
}

function renderDeviceMusicUploads() {
  const wrap = $('device-music-uploads');
  if (!wrap) return;
  wrap.replaceChildren();
  if (!deviceMusicUploads.length) {
    wrap.classList.add('hidden');
    wrap.classList.remove('flex');
    return;
  }
  wrap.classList.remove('hidden');
  wrap.classList.add('flex');
  for (const item of deviceMusicUploads) {
    const row = document.createElement('div');
    row.className = 'rounded-field border border-base-300 bg-base-200/25 px-2.5 py-2';
    const top = document.createElement('div');
    top.className = 'flex flex-wrap items-center justify-between gap-1.5 text-[11px]';
    const name = document.createElement('span');
    name.className = 'min-w-0 break-all font-medium text-base-content/85';
    name.textContent = item.name;
    const right = document.createElement('span');
    right.className = 'flex shrink-0 items-center gap-1.5';
    const statusText =
      item.status === 'pending'
        ? '等待上传'
        : item.status === 'uploading'
          ? `上传中 ${item.progress}%`
          : item.status === 'success'
            ? '上传成功'
            : item.status === 'cancelled'
              ? '已取消'
              : '上传失败';
    const badge = document.createElement('span');
    const toneClass =
      item.status === 'success'
        ? 'badge-success'
        : item.status === 'error'
          ? 'badge-error'
          : item.status === 'uploading'
            ? 'badge-warning'
            : 'badge-ghost';
    badge.className = `badge badge-xs ${toneClass}`;
    badge.textContent = statusText;
    right.appendChild(badge);
    if (item.status === 'error' && item.file) {
      const retry = document.createElement('button');
      retry.type = 'button';
      retry.className = 'btn btn-ghost btn-xs';
      retry.textContent = '重试';
      retry.disabled = deviceMusicUploading;
      retry.addEventListener('click', () => retryDeviceMusicUpload(item));
      right.appendChild(retry);
    }
    top.append(name, right);

    const bar = document.createElement('progress');
    const barTone =
      item.status === 'success'
        ? 'progress-success'
        : item.status === 'error'
          ? 'progress-error'
          : item.status === 'cancelled'
            ? 'progress-warning'
            : 'progress-primary';
    bar.className = `progress ${barTone} mt-1.5 h-1.5 w-full`;
    bar.max = 100;
    bar.value = item.status === 'success' ? 100 : Math.max(0, Math.min(100, item.progress));
    item.progressEl = bar;
    item.statusEl = badge;

    const detail = document.createElement('div');
    detail.className = 'mt-1 flex flex-wrap items-center justify-between gap-1.5 text-[10.5px] text-base-content/55';
    const size = document.createElement('span');
    size.className = 'font-mono';
    size.textContent = formatBytes(item.size);
    const note = document.createElement('span');
    note.className = item.status === 'error' ? 'text-error' : '';
    note.textContent = item.status === 'error' ? item.message : '';
    detail.append(size, note);

    row.append(top, bar, detail);
    wrap.appendChild(row);
  }
}

function renderDeviceMusicList({ loading = false, error = '' } = {}) {
  const wrap = $('device-music-list');
  if (!wrap) return;
  wrap.replaceChildren();
  if (loading) {
    const node = document.createElement('p');
    node.className = 'text-[11px] text-base-content/50';
    node.textContent = '正在加载音乐列表…';
    wrap.appendChild(node);
    return;
  }
  if (error) {
    const node = document.createElement('p');
    node.className = 'text-[11px] text-error';
    node.textContent = `加载音乐列表失败：${error}`;
    wrap.appendChild(node);
    return;
  }
  if (!deviceMusicFiles.length) {
    const empty = document.createElement('div');
    empty.className = 'rounded-field border border-dashed border-base-300 bg-base-200/20 px-3 py-4 text-center';
    const title = document.createElement('div');
    title.className = 'text-[12px] font-medium text-base-content/70';
    title.textContent = '暂无音乐';
    const hint = document.createElement('div');
    hint.className = 'mt-1 text-[10.5px] leading-relaxed text-base-content/50';
    hint.textContent = '请选择 MP3 文件上传到设备的 /sdcard/music 目录。';
    empty.append(title, hint);
    wrap.appendChild(empty);
    return;
  }
  for (const file of deviceMusicFiles) {
    const row = document.createElement('div');
    row.className = 'flex items-center justify-between gap-2 rounded-field border border-base-300 bg-base-200/25 px-2.5 py-2';
    const info = document.createElement('div');
    info.className = 'min-w-0 text-[11px] leading-relaxed';
    const title = document.createElement('div');
    title.className = 'break-all font-medium text-base-content/85';
    title.textContent = String(file.name || '');
    const meta = document.createElement('div');
    meta.className = 'break-all font-mono text-[10.5px] text-base-content/55';
    meta.textContent = `${formatBytes(file.size)} · ${file.path || `/music/${file.name}`}`;
    info.append(title, meta);
    const remove = document.createElement('button');
    remove.type = 'button';
    remove.className = 'btn btn-ghost btn-error btn-xs shrink-0';
    remove.textContent = '删除';
    remove.disabled = deviceMusicUploading;
    remove.addEventListener('click', () => deleteDeviceMusic(file));
    row.append(info, remove);
    wrap.appendChild(row);
  }
}

async function loadDeviceMusic(showToast = false) {
  let base;
  try {
    base = deviceBaseUrl();
  } catch (error) {
    deviceMusicFiles = [];
    renderDeviceMusicList({ error: error.message });
    setDeviceMusicStorage(0, 0);
    setDeviceMusicBadge('ghost', '未配置');
    setDeviceNotice('device-music-message', error.message, 'error');
    if (showToast) toast(error.message, 'error');
    return;
  }
  const seq = ++deviceMusicLoadSeq;
  deviceMusicLoading = true;
  updateDeviceMusicControls();
  if (!deviceMusicFiles.length) renderDeviceMusicList({ loading: true });
  setDeviceMusicBadge('loading', '加载中');
  try {
    const { data } = await fetchJson(
      `/api/device/music?device_url=${encodeURIComponent(base)}`,
      { method: 'GET' },
    );
    if (seq !== deviceMusicLoadSeq) return;
    deviceMusicFiles = Array.isArray(data?.files) ? data.files : [];
    renderDeviceMusicList();
    setDeviceMusicStorage(data?.total_bytes, data?.free_bytes);
    setDeviceMusicBadge('ok', `已连接 · ${deviceMusicFiles.length} 首`);
    const messageNode = $('device-music-message');
    if (messageNode?.textContent.startsWith('加载音乐列表失败')) {
      setDeviceNotice('device-music-message', '');
    }
    if (showToast) toast(`音乐列表已刷新（${deviceMusicFiles.length} 首）`, 'success');
  } catch (error) {
    if (seq !== deviceMusicLoadSeq) return;
    deviceMusicFiles = [];
    renderDeviceMusicList({ error: error.message });
    setDeviceMusicStorage(0, 0);
    setDeviceMusicBadge('error', '加载失败');
    setDeviceNotice('device-music-message', `加载音乐列表失败：${error.message}`, 'error');
    if (showToast) toast(`加载音乐列表失败：${error.message}`, 'error');
  } finally {
    if (seq === deviceMusicLoadSeq) {
      deviceMusicLoading = false;
      updateDeviceMusicControls();
    }
  }
}

function uploadDeviceMusicFile(base, item, overwrite, onProgress) {
  return new Promise((resolve, reject) => {
    const xhr = new XMLHttpRequest();
    const url =
      `/api/device/music/upload?device_url=${encodeURIComponent(base)}` +
      `&name=${encodeURIComponent(item.name)}&size=${item.file.size}` +
      (overwrite ? '&overwrite=1' : '');
    xhr.open('POST', url, true);
    xhr.setRequestHeader('X-Requested-With', 'esp-claw-hub');
    xhr.setRequestHeader('Content-Type', 'audio/mpeg');
    xhr.upload.addEventListener('progress', (event) => {
      if (event.lengthComputable && event.total > 0) {
        onProgress(Math.max(0, Math.min(100, Math.round((event.loaded / event.total) * 100))));
      }
    });
    xhr.addEventListener('load', () => {
      const text = xhr.responseText || '';
      let data = null;
      if (text) {
        try {
          data = JSON.parse(text);
        } catch {
          data = null;
        }
      }
      if (xhr.status >= 200 && xhr.status < 300) {
        resolve({ data });
        return;
      }
      let detail = text.trim() || `请求失败（HTTP ${xhr.status}）`;
      if (data && data.detail !== undefined) {
        detail = typeof data.detail === 'string' ? data.detail : JSON.stringify(data.detail);
      }
      const error = new Error(detail);
      error.status = xhr.status;
      reject(error);
    });
    xhr.addEventListener('error', () =>
      reject(new Error('无法连接服务，请确认 ESP-Claw Hub 正在运行。')),
    );
    xhr.addEventListener('timeout', () => reject(new Error('上传超时')));
    xhr.addEventListener('abort', () => reject(new Error('上传已取消')));
    xhr.send(item.file);
  });
}

async function runDeviceMusicUploadItem(base, item, allowOverwritePrompt = true) {
  const onProgress = (progress) => {
    item.progress = progress;
    if (item.progressEl) item.progressEl.value = progress;
    if (item.statusEl) item.statusEl.textContent = `上传中 ${progress}%`;
  };
  item.status = 'uploading';
  item.progress = 0;
  item.message = '';
  renderDeviceMusicUploads();
  try {
    let response;
    try {
      response = await uploadDeviceMusicFile(base, item, false, onProgress);
    } catch (error) {
      if (error.status === 409 && allowOverwritePrompt) {
        item.progress = 0;
        item.message = '等待确认是否覆盖同名文件…';
        if (item.progressEl) item.progressEl.value = 0;
        if (item.statusEl) item.statusEl.textContent = '等待确认';
        const confirmed = await confirmAction(
          `设备上已存在同名文件“${item.name}”。\n覆盖后原文件将被替换，确定继续吗？`,
          { title: '覆盖设备音乐', confirmText: '覆盖', danger: true },
        );
        if (!confirmed) {
          item.status = 'cancelled';
          item.message = '已取消，未覆盖同名文件';
          renderDeviceMusicUploads();
          return { ok: false, cancelled: true };
        }
        item.status = 'uploading';
        item.progress = 0;
        item.message = '';
        renderDeviceMusicUploads();
        response = await uploadDeviceMusicFile(base, item, true, onProgress);
      } else {
        throw error;
      }
    }
    item.status = 'success';
    item.progress = 100;
    item.message = response.data?.overwritten ? '已覆盖上传' : '上传成功';
    renderDeviceMusicUploads();
    return { ok: true, overwritten: Boolean(response.data?.overwritten) };
  } catch (error) {
    item.status = 'error';
    item.message = error.message || '上传失败';
    renderDeviceMusicUploads();
    return { ok: false, error: item.message };
  }
}

async function uploadDeviceMusic() {
  if (deviceMusicUploading) return;
  let base;
  try {
    base = deviceBaseUrl();
  } catch (error) {
    setDeviceNotice('device-music-message', error.message, 'error');
    toast(error.message, 'error');
    return;
  }
  const pending = deviceMusicPending.slice();
  if (!pending.length) {
    setDeviceNotice('device-music-message', '请先选择 MP3 文件。', 'warning');
    return;
  }
  deviceMusicPending = [];
  const input = $('device-music-file-input');
  if (input) input.value = '';
  deviceMusicUploading = true;
  const stamp = Date.now();
  deviceMusicUploads = pending.map((file, index) => ({
    id: `${stamp}-${index}`,
    file,
    name: file.name,
    size: file.size,
    status: 'pending',
    progress: 0,
    message: '',
    progressEl: null,
    statusEl: null,
  }));
  updateDeviceMusicControls();
  renderDeviceMusicUploads();
  setDeviceMusicBadge('loading', '上传中');
  setDeviceNotice('device-music-message', `正在依次上传 ${pending.length} 个 MP3 文件…`);
  let succeeded = 0;
  let cancelled = 0;
  let failed = 0;
  let lastError = '';
  try {
    for (const item of deviceMusicUploads) {
      const result = await runDeviceMusicUploadItem(base, item, true);
      if (result.ok) {
        succeeded += 1;
        await loadDeviceMusic(false);
      } else if (result.cancelled) {
        cancelled += 1;
      } else {
        failed += 1;
        lastError = result.error || '';
      }
    }
  } finally {
    deviceMusicUploading = false;
    updateDeviceMusicControls();
    renderDeviceMusicUploads();
    if (failed) {
      setDeviceMusicBadge('error', '部分失败');
      setDeviceNotice(
        'device-music-message',
        `上传结束：成功 ${succeeded} 个，取消 ${cancelled} 个，失败 ${failed} 个${
          lastError ? `（最后错误：${lastError}）` : ''
        }。`,
        'error',
      );
      toast(
        `音乐上传完成：成功 ${succeeded} 个，失败 ${failed} 个`,
        succeeded === 0 ? 'error' : 'info',
      );
    } else if (succeeded) {
      setDeviceMusicBadge('ok', `已连接 · ${deviceMusicFiles.length} 首`);
      setDeviceNotice(
        'device-music-message',
        `上传完成：成功 ${succeeded} 个${cancelled ? `，取消 ${cancelled} 个` : ''}。`,
        'success',
      );
      toast(`已上传 ${succeeded} 个音乐文件`, 'success');
    } else if (cancelled) {
      setDeviceMusicBadge('ghost', '已取消');
      setDeviceNotice('device-music-message', `已取消 ${cancelled} 个同名文件上传。`, 'info');
    }
  }
}

async function retryDeviceMusicUpload(item) {
  if (deviceMusicUploading || !item || !item.file) return;
  let base;
  try {
    base = deviceBaseUrl();
  } catch (error) {
    setDeviceNotice('device-music-message', error.message, 'error');
    toast(error.message, 'error');
    return;
  }
  deviceMusicUploading = true;
  updateDeviceMusicControls();
  renderDeviceMusicUploads();
  setDeviceMusicBadge('loading', '上传中');
  setDeviceNotice('device-music-message', `正在重新上传 ${item.name}…`);
  let result = null;
  try {
    result = await runDeviceMusicUploadItem(base, item, true);
  } finally {
    deviceMusicUploading = false;
    updateDeviceMusicControls();
    renderDeviceMusicUploads();
  }
  if (result?.ok) {
    await loadDeviceMusic(false);
    setDeviceMusicBadge('ok', `已连接 · ${deviceMusicFiles.length} 首`);
    setDeviceNotice('device-music-message', `${item.name} 上传成功。`, 'success');
    toast(`已上传 ${item.name}`, 'success');
  } else if (result?.cancelled) {
    setDeviceMusicBadge('ghost', '已取消');
    setDeviceNotice('device-music-message', `已取消覆盖 ${item.name}。`, 'info');
  } else if (result) {
    setDeviceMusicBadge('error', '上传失败');
    setDeviceNotice(
      'device-music-message',
      `上传失败：${result.error || '未知错误'}`,
      'error',
    );
    toast(`上传失败：${result.error || '未知错误'}`, 'error');
  }
}

async function deleteDeviceMusic(file) {
  if (deviceMusicUploading) return;
  let base;
  try {
    base = deviceBaseUrl();
  } catch (error) {
    toast(error.message, 'error');
    return;
  }
  const name = String(file?.name || '');
  if (!name) return;
  if (
    !(await confirmAction(
      `删除设备上的音乐文件“${name}”？此操作不可恢复。`,
      { title: '删除设备音乐', confirmText: '删除', danger: true },
    ))
  ) {
    return;
  }
  setDeviceNotice('device-music-message', `正在删除 ${name}…`);
  setDeviceMusicBadge('loading', '删除中');
  try {
    await fetchJson(
      `/api/device/music/${encodeURIComponent(name)}?device_url=${encodeURIComponent(base)}`,
      { method: 'DELETE' },
    );
    deviceMusicFiles = deviceMusicFiles.filter((item) => item.name !== name);
    renderDeviceMusicList();
    await loadDeviceMusic(false);
    setDeviceMusicBadge('ok', `已连接 · ${deviceMusicFiles.length} 首`);
    setDeviceNotice('device-music-message', `已删除 ${name}。`, 'success');
    toast(`已删除 ${name}`, 'success');
  } catch (error) {
    await loadDeviceMusic(false);
    setDeviceMusicBadge('error', '删除失败');
    setDeviceNotice('device-music-message', `删除失败：${error.message}`, 'error');
    toast(`删除失败：${error.message}`, 'error');
  }
}

function deviceGifBusy() {
  return deviceGifUploading || deviceGifDeleting;
}

function formatGifDuration(ms) {
  const value = Math.max(0, Number(ms) || 0);
  if (value < 1000) return `${Math.round(value)} 毫秒`;
  const seconds = value / 1000;
  return `${Number.isInteger(seconds) ? seconds : seconds.toFixed(1)} 秒`;
}

function setDeviceGifBadge(tone, text) {
  const badge = $('device-gif-status-badge');
  if (!badge) return;
  const toneClass =
    tone === 'ok'
      ? 'badge-success'
      : tone === 'error'
        ? 'badge-error'
        : tone === 'warning' || tone === 'loading'
          ? 'badge-warning'
          : 'badge-ghost';
  badge.className = `badge badge-sm ${toneClass}`;
  badge.textContent = text;
}

function setDeviceGifStorage(totalBytes, freeBytes) {
  const text = $('device-gif-storage');
  const bar = $('device-gif-storage-bar');
  const total = Number(totalBytes) || 0;
  const free = Number(freeBytes) || 0;
  if (!text || !bar) return;
  if (!total) {
    text.textContent = '设备存储：设备未上报容量信息';
    bar.value = 0;
    bar.title = '';
    return;
  }
  const clampedFree = Math.max(0, Math.min(free, total));
  const used = total - clampedFree;
  const percent = Math.min(100, Math.max(0, Math.round((used / total) * 100)));
  text.textContent = `设备存储：可用 ${formatBytes(clampedFree)} / 共 ${formatBytes(total)}（已用 ${percent}%）`;
  bar.value = percent;
  bar.title = `可用 ${formatBytes(clampedFree)} / 共 ${formatBytes(total)}`;
}

function setDeviceGifProgress(visible, text = '', percent = 0) {
  const wrap = $('device-gif-progress');
  const bar = $('device-gif-progress-bar');
  const label = $('device-gif-progress-text');
  if (!wrap) return;
  wrap.classList.toggle('hidden', !visible);
  if (!visible) return;
  if (label) label.textContent = text;
  if (bar) bar.value = Math.max(0, Math.min(100, Number(percent) || 0));
}

function updateDeviceGifControls() {
  const busy = deviceGifBusy();
  const pick = $('device-gif-pick-btn');
  const upload = $('device-gif-upload-btn');
  const refresh = $('device-gif-refresh-btn');
  const input = $('device-gif-file-input');
  if (pick) pick.disabled = busy;
  if (input) input.disabled = busy;
  if (upload) {
    upload.disabled = busy || !deviceGifPending;
    upload.textContent = deviceGifUploading
      ? '上传中…'
      : deviceGifInfo
        ? '替换动图'
        : '上传动图';
  }
  if (refresh) refresh.disabled = busy || deviceGifLoading;
  const selection = $('device-gif-selection');
  if (selection) {
    if (deviceGifUploading) {
      selection.textContent = '正在上传动图…';
    } else if (deviceGifDeleting) {
      selection.textContent = '正在删除动图…';
    } else if (deviceGifPending) {
      selection.textContent = `${deviceGifPending.name} · ${formatBytes(deviceGifPending.size)}`;
    } else {
      selection.textContent = '未选择文件';
    }
  }
}

function onDeviceGifFileSelected(event) {
  const input = event.target;
  const file = input?.files?.[0] || null;
  if (input) input.value = '';
  if (!file) return;
  const name = String(file.name || '');
  if (!/\.gif$/i.test(name)) {
    deviceGifPending = null;
    updateDeviceGifControls();
    setDeviceNotice('device-gif-message', '仅支持 .gif 动图文件。', 'warning');
    return;
  }
  if (!file.size || file.size > MAX_DEVICE_GIF_BYTES) {
    deviceGifPending = null;
    updateDeviceGifControls();
    setDeviceNotice(
      'device-gif-message',
      `文件无效：GIF 文件大小必须大于 0 且不超过 20 MiB（当前 ${formatBytes(file.size || 0)}）。`,
      'warning',
    );
    return;
  }
  deviceGifPending = file;
  updateDeviceGifControls();
  setDeviceNotice(
    'device-gif-message',
    `已选择 ${name}（${formatBytes(file.size)}），点击“${deviceGifInfo ? '替换动图' : '上传动图'}”开始上传。`,
  );
}

function renderDeviceGifCurrent({ loading = false, error = '' } = {}) {
  const wrap = $('device-gif-current');
  if (!wrap) return;
  wrap.replaceChildren();
  if (loading) {
    const node = document.createElement('p');
    node.className = 'text-[11px] text-base-content/50';
    node.textContent = '正在加载动图状态…';
    wrap.appendChild(node);
    return;
  }
  if (error) {
    const node = document.createElement('p');
    node.className = 'text-[11px] text-error';
    node.textContent = `加载动图状态失败：${error}`;
    wrap.appendChild(node);
    return;
  }
  if (!deviceGifInfo) {
    const empty = document.createElement('div');
    empty.className =
      'rounded-field border border-dashed border-base-300 bg-base-200/20 px-3 py-4 text-center';
    const title = document.createElement('div');
    title.className = 'text-[12px] font-medium text-base-content/70';
    title.textContent = '暂无动图';
    const hint = document.createElement('div');
    hint.className = 'mt-1 text-[10.5px] leading-relaxed text-base-content/50';
    hint.textContent = '请选择 GIF 文件上传到设备的 /sdcard/gif 目录。';
    empty.append(title, hint);
    wrap.appendChild(empty);
    return;
  }
  const gif = deviceGifInfo;
  const row = document.createElement('div');
  row.className =
    'flex items-center justify-between gap-2 rounded-field border border-base-300 bg-base-200/25 px-2.5 py-2';
  const info = document.createElement('div');
  info.className = 'min-w-0 text-[11px] leading-relaxed';
  const title = document.createElement('div');
  title.className = 'break-all font-medium text-base-content/85';
  title.textContent = String(gif.source_name || '动图');
  const meta1 = document.createElement('div');
  meta1.className = 'break-all font-mono text-[10.5px] text-base-content/55';
  meta1.textContent =
    `${Number(gif.width) || '?'}×${Number(gif.height) || '?'}` +
    ` · ${Number(gif.frame_count) || 0} 帧` +
    ` · 循环 ${formatGifDuration(gif.duration_ms)}` +
    ` · 约 ${formatBytes(gif.size)}`;
  const meta2 = document.createElement('div');
  meta2.className = 'break-all font-mono text-[10.5px] text-base-content/45';
  meta2.textContent =
    `源文件 ${formatBytes(gif.source_bytes)}` +
    ` · 包 ${gif.package || '-'}` +
    ` · /sdcard/gif/${gif.package || ''}`;
  info.append(title, meta1, meta2);
  const remove = document.createElement('button');
  remove.type = 'button';
  remove.className = 'btn btn-ghost btn-error btn-xs shrink-0';
  remove.textContent = '删除';
  remove.disabled = deviceGifBusy();
  remove.addEventListener('click', deleteDeviceGif);
  row.append(info, remove);
  wrap.appendChild(row);
}

async function loadDeviceGif(showToast = false) {
  let base;
  try {
    base = deviceBaseUrl();
  } catch (error) {
    deviceGifInfo = null;
    renderDeviceGifCurrent({ error: error.message });
    setDeviceGifStorage(0, 0);
    setDeviceGifBadge('ghost', '未配置');
    setDeviceNotice('device-gif-message', error.message, 'error');
    updateDeviceGifControls();
    if (showToast) toast(error.message, 'error');
    return;
  }
  const seq = ++deviceGifLoadSeq;
  deviceGifLoading = true;
  updateDeviceGifControls();
  if (!deviceGifInfo) renderDeviceGifCurrent({ loading: true });
  setDeviceGifBadge('loading', '加载中');
  try {
    const { data } = await fetchJson(
      `/api/device/gif?device_url=${encodeURIComponent(base)}`,
      { method: 'GET' },
    );
    if (seq !== deviceGifLoadSeq) return;
    deviceGifInfo =
      data?.gif && typeof data.gif === 'object' && data.gif.package ? data.gif : null;
    renderDeviceGifCurrent();
    setDeviceGifStorage(data?.total_bytes, data?.free_bytes);
    setDeviceGifBadge(
      'ok',
      deviceGifInfo ? `已连接 · ${Number(deviceGifInfo.frame_count) || 0} 帧` : '已连接 · 无动图',
    );
    const messageNode = $('device-gif-message');
    if (messageNode?.textContent.startsWith('加载动图状态失败')) {
      setDeviceNotice('device-gif-message', '');
    }
    updateDeviceGifControls();
    if (showToast) {
      toast(
        deviceGifInfo ? '动图状态已刷新：设备已有动图' : '动图状态已刷新：设备暂无动图',
        'success',
      );
    }
  } catch (error) {
    if (seq !== deviceGifLoadSeq) return;
    deviceGifInfo = null;
    renderDeviceGifCurrent({ error: error.message });
    setDeviceGifStorage(0, 0);
    setDeviceGifBadge('error', '加载失败');
    setDeviceNotice('device-gif-message', `加载动图状态失败：${error.message}`, 'error');
    updateDeviceGifControls();
    if (showToast) toast(`加载动图状态失败：${error.message}`, 'error');
  } finally {
    if (seq === deviceGifLoadSeq) {
      deviceGifLoading = false;
      updateDeviceGifControls();
    }
  }
}

function uploadDeviceGifFile(base, file, overwrite, onProgress) {
  return new Promise((resolve, reject) => {
    const xhr = new XMLHttpRequest();
    const url =
      `/api/device/gif/upload?device_url=${encodeURIComponent(base)}` +
      `&name=${encodeURIComponent(file.name)}&size=${file.size}` +
      (overwrite ? '&overwrite=1' : '');
    xhr.open('POST', url, true);
    xhr.setRequestHeader('X-Requested-With', 'esp-claw-hub');
    xhr.setRequestHeader('Content-Type', 'image/gif');
    xhr.upload.addEventListener('progress', (event) => {
      if (event.lengthComputable && event.total > 0) {
        const percent = Math.max(
          0,
          Math.min(100, Math.round((event.loaded / event.total) * 100)),
        );
        onProgress(percent, 'upload');
      }
    });
    xhr.upload.addEventListener('load', () => onProgress(100, 'convert'));
    xhr.addEventListener('load', () => {
      const text = xhr.responseText || '';
      let data = null;
      if (text) {
        try {
          data = JSON.parse(text);
        } catch {
          data = null;
        }
      }
      if (xhr.status >= 200 && xhr.status < 300) {
        resolve({ data });
        return;
      }
      let detail = text.trim() || `请求失败（HTTP ${xhr.status}）`;
      if (data && data.detail !== undefined) {
        detail = typeof data.detail === 'string' ? data.detail : JSON.stringify(data.detail);
      }
      const error = new Error(detail);
      error.status = xhr.status;
      reject(error);
    });
    xhr.addEventListener('error', () =>
      reject(new Error('无法连接服务，请确认 ESP-Claw Hub 正在运行。')),
    );
    xhr.addEventListener('timeout', () => reject(new Error('上传超时')));
    xhr.addEventListener('abort', () => reject(new Error('上传已取消')));
    xhr.send(file);
  });
}

async function uploadDeviceGif() {
  if (deviceGifBusy()) return;
  let base;
  try {
    base = deviceBaseUrl();
  } catch (error) {
    setDeviceNotice('device-gif-message', error.message, 'error');
    toast(error.message, 'error');
    return;
  }
  const file = deviceGifPending;
  if (!file) {
    setDeviceNotice('device-gif-message', '请先选择 GIF 文件。', 'warning');
    return;
  }
  deviceGifUploading = true;
  updateDeviceGifControls();
  setDeviceGifBadge('loading', '上传中');
  setDeviceGifProgress(true, '准备上传…', 0);
  const onProgress = (progress, phase) => {
    if (phase === 'convert') {
      setDeviceGifProgress(true, '正在转换并写入设备（可能需要几秒）…', 100);
    } else {
      const percent = Math.max(0, Math.min(100, Number(progress) || 0));
      setDeviceGifProgress(true, `正在上传到 Hub ${percent}%`, percent);
    }
  };
  let cancelled = false;
  let succeeded = false;
  try {
    let response;
    try {
      response = await uploadDeviceGifFile(base, file, false, onProgress);
    } catch (error) {
      if (error.status === 409) {
        setDeviceGifProgress(true, '等待确认是否替换当前动图…', 0);
        const confirmed = await confirmAction(
          `设备上已存在动图。上传“${file.name}”后将替换当前动图，确定继续吗？`,
          { title: '替换设备动图', confirmText: '替换', danger: true },
        );
        if (!confirmed) {
          cancelled = true;
          setDeviceNotice('device-gif-message', '已取消替换当前动图。', 'info');
          return;
        }
        setDeviceGifProgress(true, '正在上传替换文件…', 0);
        response = await uploadDeviceGifFile(base, file, true, onProgress);
      } else {
        throw error;
      }
    }
    const data = response.data || {};
    succeeded = true;
    deviceGifPending = null;
    const input = $('device-gif-file-input');
    if (input) input.value = '';
    await loadDeviceGif(false);
    const frameCount = Number(data.frame_count) || Number(deviceGifInfo?.frame_count) || 0;
    const width = Number(data.width) || Number(deviceGifInfo?.width) || 0;
    const height = Number(data.height) || Number(deviceGifInfo?.height) || 0;
    setDeviceNotice(
      'device-gif-message',
      `动图已${data.overwritten ? '替换' : '上传'}并转换：${width}×${height}，` +
        `${frameCount} 帧，循环 ${formatGifDuration(data.duration_ms)}，` +
        `占用 ${formatBytes(data.size || 0)}。`,
      'success',
    );
    toast(data.overwritten ? '设备动图已替换' : '设备动图已上传', 'success');
  } catch (error) {
    const message = error?.message || '上传失败';
    setDeviceNotice('device-gif-message', `动图上传失败：${message}`, 'error');
    toast(`动图上传失败：${message}`, 'error');
    await loadDeviceGif(false);
  } finally {
    deviceGifUploading = false;
    setDeviceGifProgress(false);
    if (!succeeded) {
      if (cancelled) {
        if (deviceGifInfo) {
          setDeviceGifBadge(
            'ok',
            `已连接 · ${Number(deviceGifInfo.frame_count) || 0} 帧`,
          );
        } else {
          setDeviceGifBadge('ghost', '已取消');
        }
      } else if (!deviceGifInfo) {
        setDeviceGifBadge('error', '上传失败');
      }
    }
    updateDeviceGifControls();
  }
}

async function deleteDeviceGif() {
  if (deviceGifBusy()) return;
  let base;
  try {
    base = deviceBaseUrl();
  } catch (error) {
    setDeviceNotice('device-gif-message', error.message, 'error');
    toast(error.message, 'error');
    return;
  }
  if (!deviceGifInfo) {
    setDeviceNotice('device-gif-message', '当前没有可删除的动图。', 'info');
    return;
  }
  const confirmed = await confirmAction(
    '删除设备上的动图？删除后将不再自动进入动图页，此操作不可恢复。',
    { title: '删除设备动图', confirmText: '删除', danger: true },
  );
  if (!confirmed) return;
  deviceGifDeleting = true;
  updateDeviceGifControls();
  renderDeviceGifCurrent();
  setDeviceGifBadge('loading', '删除中');
  setDeviceNotice('device-gif-message', '正在删除设备动图…');
  try {
    await fetchJson(`/api/device/gif?device_url=${encodeURIComponent(base)}`, {
      method: 'DELETE',
    });
    deviceGifInfo = null;
    renderDeviceGifCurrent();
    await loadDeviceGif(false);
    setDeviceNotice(
      'device-gif-message',
      '已删除设备动图，空闲时将不再自动进入动图页。',
      'success',
    );
    toast('已删除设备动图', 'success');
  } catch (error) {
    await loadDeviceGif(false);
    setDeviceGifBadge('error', '删除失败');
    setDeviceNotice('device-gif-message', `删除动图失败：${error.message}`, 'error');
    toast(`删除动图失败：${error.message}`, 'error');
  } finally {
    deviceGifDeleting = false;
    updateDeviceGifControls();
  }
}

function hashTab() {
  const name = window.location.hash.replace(/^#/, '').toLowerCase();
  if (name === 'status') return 'overview';
  return TAB_NAMES.includes(name) ? name : 'overview';
}

async function activateTab(name, { focus = false, updateHash = true, refresh = true } = {}) {
  if (!TAB_NAMES.includes(name)) name = 'overview';
  if (activeTab === 'settings' && name !== 'settings' && settingsDirty) {
    if (
      !(await confirmAction('运行参数有未保存的修改，确定离开并放弃吗？', {
        title: '离开运行参数页',
        confirmText: '放弃并离开',
        danger: true,
      }))
    ) {
      return false;
    }
    if (currentSettings) populateSettingsForm(currentSettings);
    validateSettingsLinkage();
    markSettingsClean();
  }
  if (activeTab === 'coding' && name !== 'coding' && codingDirty) {
    if (
      !(await confirmAction('开发监控有未保存的修改，确定离开并放弃吗？', {
        title: '离开开发监控页',
        confirmText: '放弃并离开',
        danger: true,
      }))
    ) {
      return false;
    }
    if (currentSettings) populateCodingForm(currentSettings);
    validateCodingForm();
    markCodingClean();
    resetCodingConfigEditing();
  }
  activeTab = name;
  document.querySelectorAll('#main-tabs [role="tab"]').forEach((button) => {
    const selected = button.dataset.tab === name;
    button.setAttribute('aria-selected', selected ? 'true' : 'false');
    button.tabIndex = selected ? 0 : -1;
    if (selected && focus) button.focus();
  });
  for (const panelName of TAB_NAMES) {
    const panel = $(`tab-${panelName}`);
    if (panel) panel.classList.toggle('hidden', panelName !== name);
  }
  if (updateHash && window.location.hash !== `#${name}`) {
    window.history.replaceState(null, '', `#${name}`);
  }
  if (name === 'device') {
    deviceFrameAnchorY = 0;
    activateDeviceSubtab(activeDeviceSubtab, { focus: false, refresh: true });
  } else if (refresh && !shuttingDown) {
    if (name === 'requests') loadRequests(false);
    else if (name === 'overview') loadStatus({ quiet: true });
    else if (name === 'coding') loadCodingConfigs(false);
    else if (name === 'diagnostics') loadDiagnostics(false, true);
  }
  window.scrollTo({ top: 0 });
  return true;
}

async function onTabKeydown(event) {
  const button = event.target.closest('#main-tabs [role="tab"]');
  if (!button) return;
  const index = TAB_NAMES.indexOf(button.dataset.tab);
  if (index < 0) return;
  let next = null;
  if (event.key === 'ArrowRight') next = (index + 1) % TAB_NAMES.length;
  else if (event.key === 'ArrowLeft') next = (index - 1 + TAB_NAMES.length) % TAB_NAMES.length;
  else if (event.key === 'Home') next = 0;
  else if (event.key === 'End') next = TAB_NAMES.length - 1;
  if (next === null) return;
  event.preventDefault();
  if ((await activateTab(TAB_NAMES[next], { focus: true })) === false) button.focus();
}

function bindEvents() {
  $('confirm-ok-btn').addEventListener('click', () => closeConfirmDialog(true));
  $('confirm-cancel-btn').addEventListener('click', () => closeConfirmDialog(false));
  $('confirm-modal-backdrop').addEventListener('click', () => closeConfirmDialog(false));
  document.addEventListener('keydown', onConfirmDialogKeydown);
  document.querySelectorAll('#main-tabs [role="tab"]').forEach((button) => {
    button.addEventListener('click', async () => {
      if (
        (await activateTab(button.dataset.tab)) === false &&
        button.getAttribute('aria-selected') !== 'true'
      ) {
        document.querySelector('#main-tabs [aria-selected="true"]')?.focus();
      }
    });
    button.addEventListener('keydown', onTabKeydown);
  });
  window.addEventListener('hashchange', async () => {
    const name = hashTab();
    if (name !== activeTab) {
      if ((await activateTab(name, { updateHash: false })) === false) {
        window.history.replaceState(null, '', `#${activeTab}`);
      }
    }
  });
  $('theme-select').addEventListener('change', (event) => {
    applyTheme(event.target.value, { persist: true });
  });
  $('refresh-btn').addEventListener('click', () => refreshAll(true));
  $('reload-device-btn').addEventListener('click', reloadDeviceAdmin);
  $('device-scan-btn').addEventListener('click', scanLanDevices);
  $('device-scan-subnet').addEventListener('keydown', (event) => {
    if (event.key === 'Enter') {
      event.preventDefault();
      scanLanDevices();
    }
  });
  document.querySelectorAll('#device-subtabs [role="tab"]').forEach((button) => {
    button.addEventListener('click', () => activateDeviceSubtab(button.dataset.deviceSubtab));
    button.addEventListener('keydown', onDeviceSubtabKeydown);
  });
  $('device-admin-frame').addEventListener('load', handleDeviceFrameLoad);
  $('device-admin-frame').addEventListener('error', handleDeviceFrameError);
  $('device-mcp-config-select').addEventListener('change', (event) => {
    selectDeviceMcpConfig(event.target.value);
  });
  $('device-mcp-new-btn').addEventListener('click', () => openDeviceMcpEditor('create'));
  $('device-mcp-edit-btn').addEventListener('click', () => {
    const config = selectedDeviceMcpConfig();
    if (config) openDeviceMcpEditor('edit', config);
  });
  $('device-mcp-delete-btn').addEventListener('click', deleteDeviceMcpConfig);
  $('device-mcp-add-file-btn').addEventListener('click', () => addDeviceMcpPackageRow('', ''));
  $('device-mcp-save-btn').addEventListener('click', saveDeviceMcpConfig);
  $('device-mcp-cancel-btn').addEventListener('click', closeDeviceMcpEditor);
  $('device-mcp-refresh-btn').addEventListener('click', () => loadDeviceMcpStatus(true));
  $('device-mcp-deploy-btn').addEventListener('click', deployDeviceMcp);
  $('device-mcp-verify-btn').addEventListener('click', verifyDeviceMcp);
  $('device-backup-refresh-btn').addEventListener('click', () => loadDeviceBackups(true));
  $('device-backup-start-btn').addEventListener('click', startDeviceBackup);
  $('device-music-pick-btn').addEventListener('click', () => {
    if (!deviceMusicUploading) $('device-music-file-input')?.click();
  });
  $('device-music-file-input').addEventListener('change', onDeviceMusicFilesSelected);
  $('device-music-upload-btn').addEventListener('click', uploadDeviceMusic);
  $('device-music-refresh-btn').addEventListener('click', () => loadDeviceMusic(true));
  $('device-gif-pick-btn').addEventListener('click', () => {
    if (!deviceGifBusy()) $('device-gif-file-input')?.click();
  });
  $('device-gif-file-input').addEventListener('change', onDeviceGifFileSelected);
  $('device-gif-upload-btn').addEventListener('click', uploadDeviceGif);
  $('device-gif-refresh-btn').addEventListener('click', () => loadDeviceGif(true));
  $('refresh-requests-btn').addEventListener('click', () => loadRequests(true));
  $('req-filter-apply-btn').addEventListener('click', applyRequestFilters);
  $('req-filter-reset-btn').addEventListener('click', resetRequestFilters);
  for (const id of ['req-filter-format', 'req-filter-status', 'req-sort', 'req-page-limit']) {
    $(id).addEventListener('change', applyRequestFilters);
  }
  $('req-export-csv-btn').addEventListener('click', () => exportRequests('csv'));
  $('req-export-json-btn').addEventListener('click', () => exportRequests('json'));
  $('request-detail-close-btn').addEventListener('click', closeRequestDetail);
  $('request-detail-backdrop').addEventListener('click', closeRequestDetail);
  document.addEventListener('keydown', (event) => {
    if (event.key === 'Escape' && detailRequestId) {
      event.preventDefault();
      closeRequestDetail();
    }
  });
  $('req-select-all').addEventListener('change', (event) => {
    if (event.target.checked) {
      for (const item of requestItems) selectedRequestIds.add(String(item.id));
    } else {
      for (const item of requestItems) selectedRequestIds.delete(String(item.id));
    }
    for (const node of requestNodeCaches.row.values()) {
      const box = node.node.querySelector('input[type="checkbox"]');
      if (box) box.checked = event.target.checked;
    }
    for (const node of requestNodeCaches.card.values()) {
      const box = node.node.querySelector('input[type="checkbox"]');
      if (box) box.checked = event.target.checked;
    }
    updateRequestSelectionUi();
  });
  $('req-delete-selected-btn').addEventListener('click', deleteSelectedRequests);
  $('req-clear-filtered-btn').addEventListener('click', () => clearRequests(false));
  $('req-clear-all-btn').addEventListener('click', () => clearRequests(true));
  $('requests-first-btn').addEventListener('click', () => goToRequestPage(1));
  $('requests-prev-btn').addEventListener('click', () => {
    goToRequestPage(Math.floor(requestOffset / requestLimit));
  });
  $('requests-next-btn').addEventListener('click', () => {
    goToRequestPage(Math.floor(requestOffset / requestLimit) + 2);
  });
  $('requests-last-btn').addEventListener('click', () => {
    goToRequestPage(Math.max(1, Math.ceil(requestTotal / requestLimit)));
  });
  $('requests-jump-form').addEventListener('submit', (event) => {
    event.preventDefault();
    jumpToRequestPageFromInput();
  });
  for (const id of ['req-filter-q', 'req-filter-from', 'req-filter-to']) {
    $(id).addEventListener('keydown', (event) => {
      if (event.key === 'Enter') {
        event.preventDefault();
        applyRequestFilters();
      }
    });
  }
  $('reload-settings-btn').addEventListener('click', async () => {
    if (
      settingsDirty &&
      !(await confirmAction('运行参数有未保存的修改，确定重新读取并放弃修改吗？', {
        title: '重新读取运行参数',
        confirmText: '放弃并重载',
        danger: true,
      }))
    ) {
      return;
    }
    if (settingsDirty && currentSettings) populateSettingsForm(currentSettings);
    validateSettingsLinkage();
    markSettingsClean();
    loadSettings(true, { resetCoding: false });
  });
  $('reload-coding-btn').addEventListener('click', async () => {
    if (
      codingDirty &&
      !(await confirmAction('开发监控有未保存的修改，确定重新读取并放弃修改吗？', {
        title: '重新读取开发监控配置',
        confirmText: '放弃并重载',
        danger: true,
      }))
    ) {
      return;
    }
    resetCodingConfigEditing();
    await Promise.all([
      loadSettings(true, { resetGeneral: false, resetCoding: true }),
      loadCodingConfigs(true),
    ]);
  });
  $('settings-reset-defaults-btn').addEventListener('click', resetSettingsDefaults);
  $('coding-reset-defaults-btn').addEventListener('click', resetCodingDefaults);
  $('settings-form').addEventListener('submit', saveSettings);
  $('settings-form').addEventListener('input', onSettingsFormChange);
  $('settings-form').addEventListener('change', onSettingsFormChange);
  $('save-settings-btn').addEventListener('click', saveSettings);
  $('coding-form').addEventListener('submit', saveCodingSettings);
  $('coding-form').addEventListener('input', onCodingFormChange);
  $('coding-form').addEventListener('change', onCodingFormChange);
  $('save-coding-btn').addEventListener('click', saveCodingSettings);
  $('coding-config-save-btn').addEventListener('click', saveCodingConfig);
  $('coding-config-cancel-edit-btn').addEventListener('click', () => {
    resetCodingConfigEditing();
    if (currentSettings) populateCodingForm(currentSettings);
    validateCodingForm();
    updateCodingDirty();
  });
  $('coding-config-name').addEventListener('keydown', (event) => {
    if (event.key === 'Enter') {
      event.preventDefault();
      saveCodingConfig();
    }
  });
  $('coding-test-btn').addEventListener('click', testCodingConnection);
  $('coding-status-btn').addEventListener('click', loadCodingStatus);
  $('refresh-voices-btn').addEventListener('click', () => {
    loadVoices(true);
    loadDefaultVoiceOptions(true);
  });
  $('preview-engine').addEventListener('change', () => {
    const speedInput = $('preview-speed');
    if (speedInput && previewSpeedAuto) {
      speedInput.value = String(engineDefaultSpeed($('preview-engine').value));
    }
    loadVoices(false);
  });
  $('preview-speed').addEventListener('input', () => {
    previewSpeedAuto = false;
  });
  $('preview-btn').addEventListener('click', previewSpeech);
  $('text-preview-btn').addEventListener('click', previewText);
  $('diagnostics-refresh-btn').addEventListener('click', () => loadDiagnostics(true, true));
  $('logs-refresh-btn').addEventListener('click', () => loadLogs(true));
  $('log-auto-follow').addEventListener('change', (event) => {
    logsAutoFollow = event.target.checked;
    if (!logsAutoFollow) logsPaused = false;
    updateLogsControls();
    if (logsAutoFollow) loadLogs(false);
  });
  $('logs-pause-btn').addEventListener('click', toggleLogsPaused);
  $('logs-copy-btn').addEventListener('click', copyLogs);
  $('logs-download-btn').addEventListener('click', downloadLogs);
  $('log-q').addEventListener('keydown', (event) => {
    if (event.key === 'Enter') {
      event.preventDefault();
      loadLogs(true);
    }
  });
  $('device-logs-refresh-btn').addEventListener('click', () => loadDeviceLogs(true));
  $('device-log-auto-follow').addEventListener('change', (event) => {
    deviceLogsAutoFollow = event.target.checked;
    if (!deviceLogsAutoFollow) deviceLogsPaused = false;
    updateDeviceLogsControls();
    if (deviceLogsAutoFollow) loadDeviceLogs(false);
  });
  $('device-logs-pause-btn').addEventListener('click', toggleDeviceLogsPaused);
  $('device-logs-copy-btn').addEventListener('click', copyDeviceLogs);
  $('device-logs-download-btn').addEventListener('click', downloadDeviceLogs);
  $('device-log-q').addEventListener('keydown', (event) => {
    if (event.key === 'Enter') {
      event.preventDefault();
      loadDeviceLogs(true);
    }
  });
  window.addEventListener('beforeunload', (event) => {
    if (!settingsDirty && !codingDirty) return;
    event.preventDefault();
    event.returnValue = '';
  });
  $('preview-text').addEventListener('keydown', (event) => {
    if ((event.ctrlKey || event.metaKey) && event.key === 'Enter') {
      event.preventDefault();
      previewSpeech();
    }
  });
  $('autostart-toggle').addEventListener('change', onAutostartChange);
  $('cache-reset-btn').addEventListener('click', resetCache);
  $('open-data-btn').addEventListener('click', openDataDir);
  $('restart-btn').addEventListener('click', restartService);
  $('shutdown-btn').addEventListener('click', shutdownService);
  document.querySelectorAll('[data-copy]').forEach((button) => {
    button.addEventListener('click', () => copyFromButton(button));
  });
}

async function init() {
  initTheme();
  initDeviceAddress();
  restoreRequestFilterState();
  updateLogsControls();
  updateDeviceLogsControls();
  bindEvents();
  await activateTab(hashTab(), { updateHash: false, refresh: false });
  setPill('loading', '连接中…');
  await loadSettings(false);
  await Promise.all([
    loadStatus({ quiet: false }),
    loadRequests(false),
    loadVoices(false),
    loadDefaultVoiceOptions(false),
    loadCodingConfigs(false),
  ]);
  if (activeTab === 'diagnostics') loadDiagnostics(false, true);
  liveTimer = window.setInterval(refreshLive, 5000);
  logsTimer = window.setInterval(maybeAutoRefreshLogs, 3000);
}

init().catch((error) => {
  console.error(error);
  toast('初始化页面失败，请刷新重试', 'error');
});
