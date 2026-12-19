"use strict";

(() => {
  const app = document.getElementById("app");
  const settings = document.getElementById("settings");
  const settingsButtons = [...document.querySelectorAll("[data-settings]")];
  const closeSettings = document.getElementById("close-settings");
  const previewToggle = document.getElementById("toggle-preview");
  const themeSelect = document.getElementById("theme-select");
  const sendSelect = document.getElementById("send-select");
  const placeholder = document.getElementById("window-placeholder");
  const windowState = document.getElementById("window-state");
  const restore = document.getElementById("restore-window");
  const darkTheme = matchMedia("(prefers-color-scheme: dark)");
  const brandOptions = [...document.querySelectorAll("[data-brand]")];
  const brandAssets = new Map(brandOptions.map((button) => [button.dataset.brand, button.querySelector("img").getAttribute("src")]));
  let brand = "classic";
  let settingsOpener;
  let captionOpener;

  function showSettings(open, focus = true) {
    settings.hidden = !open;
    app.classList.toggle("settings-mode", open);
    previewToggle.hidden = open;
    closeSettings.hidden = !open;
    for (const button of settingsButtons) button.setAttribute("aria-pressed", String(open));
    if (!focus) return;
    if (open) {
      if (matchMedia("(max-width: 1050px)").matches && !app.classList.contains("sidebar-hidden")) {
        document.getElementById("toggle-sidebar").click();
      }
      document.getElementById("settings-heading").focus();
    } else {
      const fallback = settingsButtons.find((button) => button.getClientRects().length);
      const opener = settingsOpener?.getClientRects().length ? settingsOpener : fallback;
      opener?.focus();
    }
  }

  function syncBrand(root = document) {
    const source = brandAssets.get(brand);
    for (const image of root.querySelectorAll("[data-brand-image]")) image.setAttribute("src", source);
  }

  function applyTheme() {
    const theme = themeSelect.value === "system" ? (darkTheme.matches ? "dark" : "light") : themeSelect.value;
    document.documentElement.dataset.theme = theme;
  }

  function updateShortcut() {
    const modifier = app.dataset.platform === "mac" ? "⌘" : "Ctrl";
    document.querySelector(".send").title = sendSelect.value === "enter" ? "发送 · Enter" : `发送 · ${modifier}+Enter`;
  }

  function runWindowAction(button) {
    const { windowAction } = button.dataset;
    if (windowAction === "maximize") {
      const maximized = app.classList.toggle("is-maximized");
      const state = app.dataset.platform === "mac" ? (maximized ? "退出全屏" : "进入全屏") : (maximized ? "还原窗口" : "最大化");
      button.title = state;
      button.setAttribute("aria-label", state);
      button.setAttribute("aria-pressed", String(maximized));
      if (app.dataset.platform === "windows") {
        button.querySelector("i").dataset.icon = maximized ? "restore" : "maximize";
        button.querySelector("i").replaceChildren();
        document.dispatchEvent(new Event("ziagent:render-icons"));
      }
      return;
    }

    captionOpener = button;
    windowState.textContent = windowAction === "close" ? "窗口已关闭" : "窗口已最小化";
    restore.textContent = windowAction === "close" ? "重新打开" : "恢复窗口";
    app.hidden = true;
    placeholder.hidden = false;
    restore.focus();
  }

  for (const button of settingsButtons) {
    button.addEventListener("click", () => {
      settingsOpener = button;
      showSettings(settings.hidden);
    });
  }
  closeSettings.addEventListener("click", () => showSettings(false));
  themeSelect.addEventListener("change", applyTheme);
  sendSelect.addEventListener("change", updateShortcut);
  darkTheme.addEventListener("change", applyTheme);
  for (const button of brandOptions) {
    button.addEventListener("click", () => {
      brand = button.dataset.brand;
      for (const option of brandOptions) option.setAttribute("aria-pressed", String(option === button));
      syncBrand();
    });
  }
  for (const button of document.querySelectorAll("[data-window-action]")) {
    button.addEventListener("click", () => runWindowAction(button));
  }
  restore.addEventListener("click", () => {
    placeholder.hidden = true;
    app.hidden = false;
    captionOpener?.focus();
  });

  window.ZiShell = {
    showSettings,
    settingsOpen: () => !settings.hidden,
    syncBrand,
    brandSource: () => brandAssets.get(brand),
    sendOnEnter: () => sendSelect.value === "enter",
  };
  applyTheme();
  updateShortcut();
})();
