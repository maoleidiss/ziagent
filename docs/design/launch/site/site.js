const steps = {
  wish: ["desktop-wish.webp", "在 ZiAgent 工作台输入发布清单任务", "给一个目标：读发布笔记，把验收标准写成清单。"],
  tools: ["desktop-tools.webp", "ZiAgent 实际打开笔记并调用文件工具", "执行过程中，可以展开工具调用查看输入和结果。"],
  result: ["desktop-result.webp", "ZiAgent 完成了发布清单并反馈交付结果", "清单写入工作区，结果和工具轨迹都留在会话里。"]
};
const tabs = [...document.querySelectorAll('[role="tab"]')];
const demo = document.querySelector("#demo-panel");
function showStep(tab) {
  for (const button of tabs) {
    const active = button === tab;
    button.setAttribute("aria-selected", String(active));
    button.tabIndex = active ? 0 : -1;
  }
  const [file, alt, caption] = steps[tab.dataset.shot];
  const image = document.querySelector("#demo-image");
  image.src = `assets/${file}`;
  image.alt = alt;
  document.querySelector("#demo-caption").textContent = caption;
  demo.setAttribute("aria-labelledby", tab.id);
}
for (const [index, tab] of tabs.entries()) {
  tab.addEventListener("click", () => showStep(tab));
  tab.addEventListener("keydown", event => {
    const targets = { ArrowRight: (index + 1) % tabs.length, ArrowLeft: (index + tabs.length - 1) % tabs.length, Home: 0, End: tabs.length - 1 };
    if (!(event.key in targets)) return;
    event.preventDefault();
    const next = tabs[targets[event.key]];
    showStep(next);
    next.focus();
  });
}
const dialog = document.querySelector("#film");
const video = dialog.querySelector("video");
document.querySelector("[data-film]").addEventListener("click", () => {
  dialog.showModal();
  video.play().catch(() => {});
});
dialog.addEventListener("close", () => video.pause());
video.addEventListener("error", () => { document.querySelector("#movie-status").hidden = false; });
document.querySelector(".copy").addEventListener("click", async event => {
  const code = event.currentTarget.parentElement.querySelector("code");
  const status = document.querySelector(".copy-status");
  try {
    await navigator.clipboard.writeText(code.textContent);
    status.textContent = "已复制";
  } catch {
    const selection = getSelection();
    selection.selectAllChildren(code);
    status.textContent = "命令已选中，可手动复制";
  }
});
document.querySelector("#event-log").textContent = window.ziEventLog;
