"use strict";

const paths = {
  right: '<path d="m9 18 6-6-6-6"/>',
  left: '<path d="m15 18-6-6 6-6"/>',
  down: '<path d="m6 9 6 6 6-6"/>',
  panel: '<rect x="3" y="5" width="18" height="14" rx="2"/><path d="M15 5v14"/>',
  sidebar: '<rect x="3" y="5" width="18" height="14" rx="2"/><path d="M9 5v14"/>',
  search: '<circle cx="10.5" cy="10.5" r="5.5"/><path d="m15 15 5 5"/>',
  plus: '<path d="M12 5v14M5 12h14"/>',
  minus: '<path d="M5 12h14"/>',
  maximize: '<rect x="5" y="5" width="14" height="14" rx=".5"/>',
  restore: '<rect x="5" y="8" width="11" height="11" rx=".5"/><path d="M8 8V5h11v11h-3"/>',
  settings: '<path d="m9 4 1-2h4l1 2 2 1 2-.2 2 3-1 2v3l1 2-2 3-2-.2-2 1-1 2h-4l-1-2-2-1-2 .2-2-3 1-2v-3l-1-2 2-3L7 5Z"/><circle cx="12" cy="11.5" r="3"/>',
  spark: '<path d="M12 3c1 5 4 8 9 9-5 1-8 4-9 9-1-5-4-8-9-9 5-1 8-4 9-9Z"/>',
  clip: '<path d="m20 11-8 8a5 5 0 0 1-7-7l9-9a3 3 0 0 1 4 4l-9 9a1 1 0 0 1-2-2l8-8"/>',
  chat: '<path d="M21 11.5a8.4 8.4 0 0 1-.9 3.9 8.5 8.5 0 0 1-7.6 4.6 8.4 8.4 0 0 1-3.9-.9L3 21l1.9-5.6a8.4 8.4 0 0 1-.9-3.9 8.5 8.5 0 0 1 4.6-7.6 8.4 8.4 0 0 1 3.9-.9h.5a8.5 8.5 0 0 1 8 8z"/>',
  loader: '<path d="M12 3a9 9 0 1 1-9 9"/>',
  activity: '<path d="M3 12h4l3-6 4 12 3-6h4"/>',
  check: '<path d="m5 12 4 4L19 6"/>',
  doc: '<path d="M13 3H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V10ZM13 3v7h7M8 14h8m-8 3h6"/>',
  code: '<path d="m8 6-6 6 6 6m8-12 6 6-6 6m-3-13-2 14"/>',
  "up-right": '<path d="M7 17 17 7M7 7h10v10"/>',
  "arrow-up": '<path d="M12 19V5m-6 6 6-6 6 6"/>',
  close: '<path d="m6 6 12 12M18 6 6 18"/>',
  expand: '<path d="M8 4H4v4m12-4h4v4M4 16v4h4m12-4v4h-4"/>',
  shrink: '<path d="M4 8h4V4m12 4h-4V4M8 20v-4H4m12 4v-4h4"/>',
  globe: '<circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3a14 14 0 0 1 0 18 14 14 0 0 1 0-18Z"/>',
  image: '<rect x="3" y="3" width="18" height="18" rx="2"/><circle cx="8.5" cy="8.5" r="1.5"/><path d="m21 15-5-5L5 21"/>',
  terminal: '<rect x="3" y="5" width="18" height="14" rx="2"/><path d="m7 9 3 3-3 3m6 0h4"/>',
  refresh: '<path d="M20 7v5h-5M4 17v-5h5m-3.6-4A7 7 0 0 1 17 6l3 4m-16 4 3 4a7 7 0 0 0 11.6-2"/>',
  alert: '<circle cx="12" cy="12" r="9"/><path d="M12 8v4m0 4h.01"/>',
};

const icon = (name) => `<i data-icon="${name}"></i>`;
function renderIcons(root = document) {
  for (const node of root.querySelectorAll("i[data-icon]:empty")) {
    node.setAttribute("aria-hidden", "true");
    node.innerHTML = `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round">${paths[node.dataset.icon]}</svg>`;
  }
}

const get = (id) => document.getElementById(id);
const app = get("app");
const panel = get("preview-content");
const thread = get("thread-content");
const originalThread = thread.innerHTML;
const tabs = [...document.querySelectorAll("[data-tab]")];
const message = get("message");
const windowTabs = get("window-tabs");
const sessionList = get("session-list");
const resourcePicker = get("resource-picker");
const resourceOptions = get("resource-options");
const previewResource = get("preview-resource");
const composer = get("composer");
const composeAdd = get("compose-add");
const modelPicker = window.ZiModels.bind();
const filePicker = get("file-picker");
const attachmentList = get("attachments");
const send = composer.querySelector(".send");
const narrowPreview = matchMedia("(max-width: 780px)");
const reducedMotion = matchMedia("(prefers-reduced-motion: reduce)");

function createSession(title, variant, tab = "office") {
  return {
    title, variant, tab, format: "docx", page: 0, revision: 2, browser: 0,
    zoom: false, source: "txt", officeError: variant === "error", expanded: false,
    draft: "", scroll: 0, messages: [], activity: {}, attachments: [], modelSettings: {},
    visible: variant === "new" ? false : undefined,
  };
}

const sessions = new Map([
  ["research", createSession("桌面工作台评审", "research")],
  ["running", createSession("资源预览验证", "running", "browser")],
  ["error", createSession("Office 预览失败", "error")],
]);
const sessionOrder = [...sessions.keys()];
const openSessions = ["research", "running"];
let activeSession = "research";
let state = sessions.get(activeSession);
let draftNumber = 0;
let unmountTrace;
const sources = [
  { path: "v2.tauri.app/reference/webview-versions", title: "系统 WebView", copy: "Windows 使用 WebView2，macOS 使用 WKWebView。桌面壳和网页预览的成本需要分别记录。", url: "https://v2.tauri.app/reference/webview-versions/" },
  { path: "docs.flutter.dev/platform-integration/desktop", title: "Flutter 桌面支持", copy: "Flutter 自绘桌面界面。网页预览由平台 WebView 插件提供，Windows 与 macOS 需分别验证。", url: "https://docs.flutter.dev/platform-integration/desktop" },
];
const textLines = {
  txt: ["ZiAgent / 预览服务边界", "", "Runtime", "  Session、Run 与 Artifact 的事实来源", "  REST 提交命令，WebSocket 订阅事件", "", "Preview", "  资源请求携带 artifact_id 与 revision", "  源文件更新后切换到新版本", "  网页只在独立预览上下文内运行", "", "Terminal", "  主机持有 PTY，客户端按序显示输出", "  只读日志和交互终端明确区分", "", "Sync", "  首版绑定同一执行主机", "  密钥与任意本地目录留在原设备"],
  rust: ["// 设计草稿 · 用于讨论资源身份", "", "pub struct PreviewRef {", "    pub artifact_id: String,", "    pub revision: u64,", "    pub kind: PreviewKind,", "}", "", "pub enum PreviewKind {", "    Browser,", "    Office,", "    Image,", "    TerminalLog,", "    Text,", "}"],
};
const officeFiles = {
  docx: { name: "桌面工作台设计.docx", units: ["第 1 页", "第 2 页"] },
  xlsx: { name: "框架对照.xlsx", units: ["候选比较", "内存采样"] },
  pptx: { name: "桌面演进路线.pptx", units: ["第 1 张", "第 2 张"] },
};

function iconButton(action, label, name, disabled = false) {
  return `<button class="icon-button" type="button" data-action="${action}" title="${label}" aria-label="${label}" ${disabled ? "disabled" : ""}>${icon(name)}</button>`;
}

function browserView() {
  const source = sources[state.browser];
  return `<div class="stage browser-stage"><article class="web-page">
    <div class="site-origin">${icon("globe")}${source.path}</div>
    <h3>${source.title}</h3><p>${source.copy}</p>
    <a href="${source.url}" target="_blank" rel="noopener noreferrer">打开官方文档 ↗</a>
    <div class="source-list">
      ${sources.map((item, index) => `<button data-browser="${index}">${item.title}${icon("right")}</button>`).join("")}
    </div>
  </article></div>`;
}

function officePaper() {
  const alternate = state.page === 1;
  if (state.format === "xlsx") {
    return `<div class="paper-label">对照表</div><h3>${alternate ? "内存采样" : "框架与预览"}</h3><hr>
      <table><thead><tr><th>候选</th><th>${alternate ? "工作集" : "主界面"}</th><th>${alternate ? "私有内存" : "网页引擎"}</th></tr></thead><tbody>
      <tr><td>Tauri 2</td><td>${alternate ? "待测" : "系统 WebView"}</td><td>${alternate ? "待测" : "系统 WebView"}</td></tr>
      <tr><td>Flutter</td><td>${alternate ? "待测" : "自绘"}</td><td>${alternate ? "待测" : "独立插件"}</td></tr>
      <tr><td>Slint</td><td>${alternate ? "待测" : "原生渲染"}</td><td>${alternate ? "待测" : "单独接入"}</td></tr>
      </tbody></table>`;
  }
  if (state.format === "pptx") {
    return `<div class="paper-label">ZIAGENT / DESKTOP</div><h3>${alternate ? "开放设备配对" : "一个工作区，多种预览"}</h3><hr>
      <p>${alternate ? "手机查看同一主机上的会话、审批和产物。设备级授权保持明确。" : "在同一条对话里交付结果，右侧打开文档、图片或审阅日志。"}</p>`;
  }
  return alternate
    ? `<div class="paper-label">ZIAGENT / 设计研究</div><h3>查看与恢复</h3><hr><h4>文档版本</h4><p>保存后切换到新预览，保留当前查看位置。</p><h4>预览异常</h4><p>转换失败时继续显示上一次可用页，并提供重试入口。</p><h4>长文本</h4><p>在资源预览中展开查看，按 Esc 恢复并排布局。</p>`
    : `<div class="paper-label">ZIAGENT / 设计研究</div><h3>桌面工作台设计</h3><p class="paper-meta">2026.11.22 · 第 ${state.revision} 版</p><hr>
      <h4>界面布局</h4><p>从会话找到任务，在对话中查看过程与产物，在右侧对照文件版本或执行结果。</p>
      <table><thead><tr><th>区域</th><th>主要内容</th></tr></thead><tbody>
      <tr><td>会话栏</td><td>新建、搜索、按工作区浏览</td></tr>
      <tr><td>对话</td><td>消息、进度与产物</td></tr>
      <tr><td>预览</td><td>文件、网页与终端输出</td></tr>
      </tbody></table>
      <h4>窗口差异</h4><p>Windows 窗口按钮在右上，macOS 按钮在左上。会话栏在两版中均贯穿整个窗口。</p>`;
}

function officeView() {
  return `<div class="stage">
    ${state.officeError ? '<div class="notice"><strong>预览更新失败</strong><p>转换器不可用。下方保留上一版。</p><button class="tool-button" data-action="retry">重试演示</button></div>' : ""}
    <article class="paper">${officePaper()}</article>
  </div>`;
}

function imageView() {
  return `<div class="stage image-stage" data-zoom="${state.zoom ? "2" : "1"}">
    <img src="c2.webp" alt="ZiAgent C2 橙发侧辫角色设计图">
  </div>`;
}

function terminalView() {
  const prompt = app.dataset.platform === "mac" ? "ziagent % " : "PS D:\\DemoApp&gt; ";
  return `<div class="stage terminal" aria-label="只读日志"><pre>${prompt}preview render 桌面工作台设计.docx

14:28:17  读取文档副本
14:28:17  生成预览页 1–2
14:28:18  发布产物修订 2
<span class="success">14:28:18  渲染完成 · exit 0</span>

${prompt}<span aria-hidden="true">▌</span></pre></div>`;
}

function textView() {
  const lines = textLines[state.source];
  return `<div class="stage source-stage"><ol class="code-lines">${lines.map((line) => `<li><code class="${line.startsWith("//") ? "comment" : ""}">${line || " "}</code></li>`).join("")}</ol></div>`;
}

const renderers = { browser: browserView, office: officeView, image: imageView, terminal: terminalView, text: textView };

function resourceIdentity() {
  switch (state.tab) {
    case "browser": return ["globe", sources[state.browser].title];
    case "office": return ["doc", officeFiles[state.format].name];
    case "image": return ["image", "C2 品牌原图"];
    case "terminal": return ["terminal", "Office 渲染 · 只读日志"];
    case "text": return ["code", state.source === "txt" ? "预览服务边界.txt" : "preview.rs"];
  }
}

function resourceMenu() {
  switch (state.tab) {
    case "office": {
      const file = officeFiles[state.format];
      return `<label class="menu-choice">文件格式<select id="office-format" aria-label="Office 文件格式">
        ${Object.keys(officeFiles).map((format) => `<option value="${format}" ${state.format === format ? "selected" : ""}>${format.toUpperCase()}</option>`).join("")}
      </select></label>
      <div class="menu-pager"><span>${file.units[state.page]} / ${file.units.length}</span><div>
        ${iconButton("previous-page", "上一页", "left", state.page === 0)}
        ${iconButton("next-page", "下一页", "right", state.page === file.units.length - 1)}
      </div></div>
      <button class="menu-row" type="button" data-action="revision">${icon("refresh")} 刷新样张</button>`;
    }
    case "browser": return `<div class="menu-pager"><span>历史</span><div>
      ${iconButton("back", "后退", "left", state.browser === 0)}
      ${iconButton("forward", "前进", "right", state.browser === sources.length - 1)}
    </div></div><button class="menu-row" type="button" data-action="reload">${icon("refresh")} 重新显示摘要</button>`;
    case "image": return `<button class="menu-row" type="button" data-action="zoom">${icon("image")} ${state.zoom ? "适应窗口" : "查看原尺寸"}</button>`;
    case "text": return `<label class="menu-choice">文本文件<select id="source-format" aria-label="文本文件"><option value="txt">TXT</option><option value="rust" ${state.source === "rust" ? "selected" : ""}>Rust</option></select></label>`;
    default: return "";
  }
}

function renderPreview() {
  panel.innerHTML = renderers[state.tab]();
  const [symbol, title] = resourceIdentity();
  previewResource.innerHTML = `${icon(symbol)}<span>${title}</span>${icon("down")}`;
  resourceOptions.innerHTML = resourceMenu();
  for (const tab of tabs) {
    tab.setAttribute("aria-pressed", String(tab.dataset.tab === state.tab));
  }
  get("attach-preview").disabled = app.classList.contains("collapsed");
  renderIcons(resourcePicker);
  renderIcons(panel);
}

function showPreview(visible, remember = true) {
  if (remember) state.visible = visible;
  if (!visible && app.classList.contains("expanded")) setExpanded(false, remember);
  app.classList.toggle("collapsed", !visible);
  if (!visible) resourcePicker.open = false;
  get("attach-preview").disabled = !visible;
  get("toggle-preview").setAttribute("aria-expanded", String(visible));
}

function setExpanded(expanded, remember = true) {
  if (remember) state.expanded = expanded;
  if (expanded) showPreview(true, remember);
  app.classList.toggle("expanded", expanded);
  const control = get("expand-preview");
  const label = expanded ? "退出展开" : "展开预览";
  control.title = label;
  control.setAttribute("aria-label", label);
  control.setAttribute("aria-pressed", String(expanded));
  control.innerHTML = icon(expanded ? "shrink" : "expand");
  renderIcons(control);
}

function openPreview(tab) {
  state.tab = tab;
  showPreview(true);
  renderPreview();
  animateSwap(panel);
}

const sidebar = get("sidebar");
const sidebarToggle = get("toggle-sidebar");
const searchButton = get("search-button");
const query = get("session-query");
const overlaySidebar = matchMedia("(max-width: 1050px)");
function showSidebar(visible) {
  app.classList.toggle("sidebar-hidden", !visible);
  sidebarToggle.setAttribute("aria-expanded", String(visible));
  if (visible) animateSwap(sidebar);
}

function filterSessions() {
  const phrase = query.value.trim().toLocaleLowerCase();
  let hasMatches = false;
  for (const item of sessionList.querySelectorAll("[data-session]")) {
    item.hidden = !sessions.get(item.dataset.session).title.toLocaleLowerCase().includes(phrase);
    hasMatches ||= !item.hidden;
  }
  get("no-results").hidden = hasMatches;
}

function showSearch(visible) {
  get("session-search").hidden = !visible;
  searchButton.setAttribute("aria-expanded", String(visible));
  if (visible) {
    query.focus();
  } else {
    query.value = "";
    filterSessions();
    searchButton.focus();
  }
}

function animateSwap(node) {
  if (reducedMotion.matches || !node.animate) return;
  for (const animation of node.getAnimations()) animation.cancel();
  node.animate([{ opacity: .6, transform: "translateY(3px)" }, { opacity: 1, transform: "translateY(0)" }], {
    duration: 150,
    easing: "cubic-bezier(.2,0,0,1)",
  });
}

function sessionIcon(session) {
  if (session.variant === "running") return "loader";
  if (session.officeError) return "alert";
  return "chat";
}

function renderSessions() {
  windowTabs.innerHTML = openSessions.map((id) => {
    const session = sessions.get(id);
    const selected = activeSession === id;
    return `<div class="window-tab ${selected ? "is-active" : ""}" role="presentation">
      <button id="window-tab-${id}" type="button" role="tab" aria-controls="conversation" aria-selected="${selected}" tabindex="${selected ? 0 : -1}" data-window="${id}" title="${session.title}">
        <span class="tab-${session.variant}">${icon(sessionIcon(session))}</span><span class="tab-title">${session.title}</span>
      </button>
      <button class="icon-button" tabindex="-1" type="button" data-close-window="${id}" title="关闭标签" aria-label="关闭标签 ${session.title}">${icon("close")}</button>
    </div>`;
  }).join("");
  sessionList.innerHTML = sessionOrder.map((id) => {
    const session = sessions.get(id);
    return `<button class="list-button" data-session="${id}" aria-current="${activeSession === id}">
    ${icon(sessionIcon(session))}<span>${session.title}</span>
    ${session.variant === "running" ? '<small class="row-status">执行中</small>' : ""}
  </button>`;
  }).join("");
  renderIcons(windowTabs);
  renderIcons(sessionList);
  filterSessions();
}

function responseExample(variant, text) {
  return `<section class="response" aria-label="ZiAgent 回复">
    <div class="speaker"><span class="mini-mark"><img data-brand-image src="${window.ZiShell.brandSource()}" alt="" width="20" height="20"></span><strong>ZiAgent</strong><time>14:41</time></div>
    <div class="trace-host" data-activity="${variant}"></div>
    <p>${text}</p>
  </section>`;
}

function addBubble({ text, attachments }) {
  const bubble = document.createElement("div");
  bubble.className = "human";
  const content = document.createElement("div");
  content.className = "human-entry";
  if (text) {
    const paragraph = document.createElement("p");
    paragraph.textContent = text;
    content.append(paragraph);
  }
  if (attachments.length) {
    const row = document.createElement("div");
    row.className = "sent-attachments";
    for (const { title } of attachments) {
      const chip = document.createElement("span");
      chip.textContent = title;
      row.append(chip);
    }
    content.append(row);
  }
  bubble.append(content);
  thread.append(bubble);
}

function renderSession() {
  unmountTrace?.();
  unmountTrace = undefined;
  get("thread-title").textContent = state.title;
  const status = get("thread-status");
  status.parentElement.dataset.status = state.variant === "error" && !state.officeError ? "research" : state.variant;
  get("conversation").setAttribute("data-session-id", activeSession);
  switch (state.variant) {
    case "research":
      status.textContent = "已完成";
      thread.innerHTML = originalThread;
      break;
    case "running":
      status.textContent = "执行中";
      thread.innerHTML = responseExample("running", "浏览器资料已可查看。Office 样张就绪后，再核对长文本的展开状态。");
      break;
    case "error":
      status.textContent = state.officeError ? "需要处理" : "已恢复";
      thread.innerHTML = state.officeError
        ? responseExample("error", "源文件已保存，右侧保留上一次可用预览。")
        : responseExample("recovered", "演示转换已恢复。预览区已显示新版本。");
      break;
    case "new":
      status.textContent = "草稿";
      thread.innerHTML = state.messages.length ? "" : '<p class="empty">说出你的愿望，开始一个新会话。</p>';
      break;
  }
  for (const sent of state.messages) addBubble(sent);
  window.ZiShell.syncBrand(thread);
  renderIcons(thread);
  const traceHost = thread.querySelector("[data-activity]");
  if (traceHost) unmountTrace = window.ZiTrace.mount(traceHost, traceHost.dataset.activity, state.activity);
  message.value = state.draft;
  modelPicker.activate(activeSession, state.modelSettings);
  composeAdd.open = false;
  resourcePicker.open = false;
  renderAttachments();
  const shouldExpand = state.expanded;
  showPreview(state.visible ?? !narrowPreview.matches, false);
  setExpanded(shouldExpand, false);
  renderPreview();
  get("thread-scroll").scrollTop = state.scroll;
  renderSessions();
}

function switchSession(id, focusTab = false) {
  if (window.ZiShell.settingsOpen()) window.ZiShell.showSettings(false, false);
  if (!openSessions.includes(id)) openSessions.push(id);
  if (activeSession !== id) {
    state.draft = message.value;
    state.scroll = get("thread-scroll").scrollTop;
    activeSession = id;
    state = sessions.get(id);
    renderSession();
    animateSwap(thread);
  }
  if (focusTab) get(`window-tab-${id}`).focus({ preventScroll: true });
}

function newSession() {
  const id = `draft-${++draftNumber}`;
  const title = draftNumber === 1 ? "新会话" : `新会话 ${draftNumber}`;
  sessions.set(id, createSession(title, "new"));
  sessionOrder.unshift(id);
  switchSession(id);
  if (overlaySidebar.matches) showSidebar(false);
  message.focus();
}

function closeSession(id) {
  const index = openSessions.indexOf(id);
  openSessions.splice(index, 1);
  if (id !== activeSession) {
    renderSessions();
    get(`window-tab-${activeSession}`).focus();
  } else if (openSessions.length) {
    switchSession(openSessions[Math.min(index, openSessions.length - 1)], true);
  } else {
    newSession();
  }
}

let toastTimer;
function notify(message) {
  const toast = get("toast");
  toast.textContent = message;
  toast.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => { toast.hidden = true; }, 2300);
}

function useAction(action) {
  switch (action) {
    case "back": state.browser -= 1; break;
    case "forward": state.browser += 1; break;
    case "reload": notify("已重新显示网页摘要"); break;
    case "revision":
      if (state.officeError) { notify("转换器不可用，保留上一版"); return; }
      state.revision += 1;
      notify("已切换到示例文档的新版本");
      break;
    case "previous-page": state.page -= 1; break;
    case "next-page": state.page += 1; break;
    case "retry":
      state.officeError = false;
      state.revision += 1;
      state.draft = message.value;
      renderSession();
      notify("演示转换已恢复");
      break;
    case "zoom": state.zoom = !state.zoom; break;
  }
  const menuWasOpen = resourcePicker.open;
  renderPreview();
  const refreshed = resourceOptions.querySelector(`[data-action="${action}"]:not(:disabled)`);
  (menuWasOpen ? refreshed || previewResource : panel).focus({ preventScroll: true });
}

document.addEventListener("click", (event) => {
  if (resourcePicker.open && !resourcePicker.contains(event.target)) resourcePicker.open = false;
  if (composeAdd.open && !composeAdd.contains(event.target)) composeAdd.open = false;
  const button = event.target.closest("button");
  if (!button) return;
  const { tab, preview, session, action, browser, window: windowId, closeWindow } = button.dataset;
  if (windowId) switchSession(windowId, true);
  if (closeWindow) closeSession(closeWindow);
  if (session) {
    switchSession(session, true);
    if (overlaySidebar.matches) showSidebar(false);
  }
  if (tab) {
    openPreview(tab);
    resourcePicker.open = false;
    previewResource.focus();
  }
  if (preview) openPreview(preview);
  if (action) useAction(action);
  if (browser !== undefined) {
    state.browser = Number(browser);
    renderPreview();
    panel.focus();
  }
});

resourceOptions.addEventListener("change", (event) => {
  if (event.target.id === "office-format") {
    state.format = event.target.value;
    state.page = 0;
  }
  if (event.target.id === "source-format") state.source = event.target.value;
  renderPreview();
  get(event.target.id)?.focus();
});

sidebarToggle.addEventListener("click", () => showSidebar(app.classList.contains("sidebar-hidden")));
get("narrow-collapse").addEventListener("click", () => {
  showSidebar(false);
  sidebarToggle.focus();
});
searchButton.addEventListener("click", () => showSearch(get("session-search").hidden));
query.addEventListener("input", filterSessions);
get("new-session").addEventListener("click", newSession);
get("toggle-preview").addEventListener("click", () => showPreview(app.classList.contains("collapsed")));
get("close-preview").addEventListener("click", () => {
  showPreview(false);
  get("toggle-preview").focus();
});
get("expand-preview").addEventListener("click", () => setExpanded(!app.classList.contains("expanded")));

get("resource-types").addEventListener("keydown", (event) => {
  const position = tabs.indexOf(event.target);
  const offsets = { ArrowLeft: -1, ArrowRight: 1, Home: -position, End: tabs.length - 1 - position };
  if (position < 0 || !(event.key in offsets)) return;
  event.preventDefault();
  const next = tabs[(position + offsets[event.key] + tabs.length) % tabs.length];
  next.focus();
});

windowTabs.addEventListener("keydown", (event) => {
  const id = event.target.dataset.window;
  if (!id) return;
  const index = openSessions.indexOf(id);
  const positions = { ArrowLeft: (index - 1 + openSessions.length) % openSessions.length, ArrowRight: (index + 1) % openSessions.length, Home: 0, End: openSessions.length - 1 };
  if (event.key === "Delete") {
    event.preventDefault();
    closeSession(id);
  } else if (event.key in positions) {
    event.preventDefault();
    switchSession(openSessions[positions[event.key]], true);
  }
});

document.addEventListener("keydown", (event) => {
  if (event.key === "Escape") {
    if (resourcePicker.open) {
      resourcePicker.open = false;
      previewResource.focus();
    } else if (composeAdd.open) {
      composeAdd.open = false;
      composeAdd.querySelector("summary").focus();
    } else if (window.ZiShell.settingsOpen()) {
      window.ZiShell.showSettings(false);
    } else if (event.target === query && !get("session-search").hidden) {
      showSearch(false);
    } else if (app.classList.contains("expanded")) {
      setExpanded(false);
      get("expand-preview").focus();
    } else if (overlaySidebar.matches && !app.classList.contains("sidebar-hidden")) {
      showSidebar(false);
      sidebarToggle.focus();
    }
  }
  if (!window.ZiShell.settingsOpen() && (event.ctrlKey || event.metaKey) && event.shiftKey && event.key.toLowerCase() === "p") {
    event.preventDefault();
    showPreview(app.classList.contains("collapsed"));
  }
});

function previewLimit() {
  const sidebarWidth = overlaySidebar.matches ? 0 : sidebar.offsetWidth;
  return app.clientWidth - sidebarWidth - 350;
}

function bindDivider(handle, pane, variable, minimum, limit, direction) {
  const setWidth = (width) => {
    const maximum = Math.max(minimum, limit());
    const adjusted = Math.round(Math.max(minimum, Math.min(width, maximum)));
    app.style.setProperty(variable, `${adjusted}px`);
    handle.setAttribute("aria-valuemin", String(minimum));
    handle.setAttribute("aria-valuemax", String(maximum));
    handle.setAttribute("aria-valuenow", String(adjusted));
  };
  handle.addEventListener("pointerdown", (event) => handle.setPointerCapture(event.pointerId));
  handle.addEventListener("pointermove", (event) => {
    if (!handle.hasPointerCapture(event.pointerId)) return;
    const frame = app.getBoundingClientRect();
    const width = direction === 1 ? event.clientX - frame.left : frame.right - event.clientX;
    setWidth(width);
  });
  handle.addEventListener("keydown", (event) => {
    if (!["ArrowLeft", "ArrowRight"].includes(event.key)) return;
    event.preventDefault();
    const scroll = event.key === "ArrowRight" ? 16 : -16;
    setWidth(pane.offsetWidth + direction * scroll);
  });
}

const preview = get("preview");
bindDivider(get("divider"), preview, "--preview-width", 305, previewLimit, -1);
bindDivider(get("sidebar-divider"), sidebar, "--sidebar-width", app.dataset.platform === "mac" ? 192 : 175, () => {
  const previewWidth = app.classList.contains("expanded") ? 0 : preview.offsetWidth;
  return Math.min(320, app.clientWidth - previewWidth - 350);
}, 1);

function syncComposer() {
  message.style.height = "auto";
  message.style.height = `${Math.min(150, Math.max(45, message.scrollHeight))}px`;
  send.disabled = !message.value.trim() && state.attachments.length === 0;
}

function renderAttachments() {
  attachmentList.replaceChildren();
  state.attachments.forEach(({ title, kind }, index) => {
    const item = document.createElement("div");
    item.className = "attachment-chip";
    item.innerHTML = `${icon(kind === "file" ? "clip" : "panel")}<span></span><button class="icon-button" type="button">${icon("close")}</button>`;
    item.querySelector("span").textContent = title;
    const button = item.querySelector("button");
    button.setAttribute("aria-label", `移除 ${title}`);
    button.addEventListener("click", () => {
      state.attachments.splice(index, 1);
      renderAttachments();
      message.focus();
    });
    attachmentList.append(item);
  });
  attachmentList.hidden = state.attachments.length === 0;
  renderIcons(attachmentList);
  syncComposer();
}

function attach(items) {
  for (const item of items) {
    if (!state.attachments.some(({ title, kind }) => title === item.title && kind === item.kind)) {
      state.attachments.push(item);
    }
  }
  composeAdd.open = false;
  renderAttachments();
  message.focus();
}

function attachFiles(files) {
  attach(Array.from(files, (file) => ({ title: file.name, kind: "file" })));
}

get("attach-file").addEventListener("click", () => filePicker.click());
filePicker.addEventListener("change", () => {
  attachFiles(filePicker.files);
  filePicker.value = "";
});
get("attach-preview").addEventListener("click", () => attach([{ title: resourceIdentity()[1], kind: "preview" }]));
message.addEventListener("input", syncComposer);
composer.addEventListener("dragover", (event) => {
  if (!event.dataTransfer.types.includes("Files")) return;
  event.preventDefault();
  composer.classList.add("is-dragover");
});
composer.addEventListener("dragleave", (event) => {
  if (!composer.contains(event.relatedTarget)) composer.classList.remove("is-dragover");
});
composer.addEventListener("drop", (event) => {
  composer.classList.remove("is-dragover");
  if (!event.dataTransfer.files.length) return;
  event.preventDefault();
  attachFiles(event.dataTransfer.files);
});

composer.addEventListener("submit", (event) => {
  event.preventDefault();
  const text = message.value.trim();
  if (!text && !state.attachments.length) return;
  const sent = { text, attachments: state.attachments };
  state.messages.push(sent);
  thread.querySelector(".empty")?.remove();
  addBubble(sent);
  message.value = "";
  state.draft = "";
  state.attachments = [];
  renderAttachments();
  get("thread-scroll").scrollTop = get("thread-scroll").scrollHeight;
  notify("已添加演示消息");
  message.focus();
});
message.addEventListener("keydown", (event) => {
  if (event.isComposing || event.keyCode === 229 || event.key !== "Enter" || event.shiftKey) return;
  if (window.ZiShell.sendOnEnter() || event.ctrlKey || event.metaKey) {
    event.preventDefault();
    if (!send.disabled) composer.requestSubmit();
  }
});

if (overlaySidebar.matches) showSidebar(false);
overlaySidebar.addEventListener("change", (event) => showSidebar(!event.matches));
narrowPreview.addEventListener("change", () => {
  if (state.visible === undefined) showPreview(!narrowPreview.matches, false);
});
document.addEventListener("ziagent:render-icons", () => renderIcons());
renderIcons();
renderSession();
