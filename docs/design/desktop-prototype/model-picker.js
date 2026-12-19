"use strict";

(() => {
  const labels = { inherit: "继承", off: "关闭", minimal: "极低", low: "低", medium: "中", high: "高", xhigh: "极高", max: "最高" };
  const levels = ["minimal", "low", "medium", "high", "xhigh", "max"];
  const exampleCatalog = [
    { reference: "configured/review-gemini", name: "Gemini 3.8 Flash", protocol: "gemini", reasoning: { mode: "gemini_level", levels: levels.slice(0, 4) } },
    { reference: "configured/review-gpt", name: "GPT-5", protocol: "openai_responses", reasoning: { mode: "openai", levels, can_disable: true } },
    { reference: "configured/review-claude", name: "Claude Sonnet 4.5", protocol: "anthropic", reasoning: { mode: "anthropic_adaptive", levels: ["low", "medium", "high", "max"] } },
  ];

  function createHost({ sessionId, request }) {
    const route = (key) => {
      const id = sessionId(key);
      if (!id) throw new Error("此标签尚未绑定 ZiAgent 会话");
      return `/v1/sessions/${encodeURIComponent(id)}`;
    };
    return {
      read: (key) => request(route(key), { method: "GET" }),
      command: (key, command) => request(`${route(key)}/commands`, {
        method: "POST",
        body: {
          request_id: Array.from(crypto.getRandomValues(new Uint8Array(16)), (byte) => byte.toString(16).padStart(2, "0")).join(""),
          command,
        },
      }),
    };
  }

  function choices(model) {
    const capability = model?.reasoning;
    if (!capability?.mode) return ["inherit"];
    return ["inherit", ...(capability.can_disable ? ["off"] : []), ...levels.filter((value) => capability.levels?.includes(value))];
  }

  function activeModel(view) {
    const catalog = view?.model_catalog ?? [];
    if (view?.model_reference) return catalog.find(({ reference }) => reference === view.model_reference);
    const matches = catalog.filter(({ name }) => name === view?.model);
    return matches.length === 1 ? matches[0] : undefined;
  }

  function effortValue(view) {
    return view?.effort === "关闭推理" ? "off" : view?.effort ?? "inherit";
  }

  function demoView() {
    return { model_catalog: exampleCatalog, model: exampleCatalog[0].name, model_reference: exampleCatalog[0].reference, effort: null, effort_source: "omitted" };
  }

  function demoCommand(view, command) {
    if (command.type === "model") {
      const model = view.model_catalog.find(({ reference }) => reference === command.name);
      if (!model || !choices(model).includes(effortValue(view))) throw new Error("目标模型不支持当前思考档位，可先恢复继承。");
      return { ...view, model: model.name, model_reference: model.reference };
    }
    return {
      ...view,
      effort: command.value === "inherit" ? null : command.value,
      effort_source: command.value === "inherit" ? "omitted" : "session",
    };
  }

  function bind() {
    const byId = (id) => document.getElementById(id);
    const details = byId("composer-model");
    const slider = byId("effort-slider");
    const caption = byId("effort-caption");
    const options = byId("model-choices");
    const track = byId("effort-track");
    const reset = byId("reset-effort");
    const switchButton = byId("choose-model");
    const host = window.ZiAgentModelHost;
    let current;
    let showingList = false;
    let currentScale = ["inherit"];

    function showList(show, moveFocus = true) {
      showingList = show;
      byId("model-effort-view").hidden = show;
      byId("model-list-view").hidden = !show;
      render();
      if (moveFocus) {
        const selected = options.querySelector('[aria-pressed="true"]');
        (show ? selected || options.querySelector("button") || byId("model-back") : switchButton).focus();
      }
    }

    function paintCaption(index, preview = false) {
      const value = currentScale[index] || "inherit";
      const effective = effortValue(current.state.view);
      const confirmed = labels[effective] ?? effective;
      const text = preview ? labels[value] : (current.state.view?.effort_source === "session" && !current.state.view.effort ? "省略" : confirmed);
      const visual = preview ? value : effective;
      const fraction = currentScale.length === 1 ? 0 : index / (currentScale.length - 1);
      track.style.setProperty("--progress", String(fraction));
      details.dataset.effort = visual;
      caption.textContent = text;
      slider.setAttribute("aria-valuetext", preview ? labels[value] : text);
    }

    function renderChoices(view, active, pending) {
      options.replaceChildren();
      for (const model of view?.model_catalog ?? []) {
        const button = document.createElement("button");
        button.type = "button";
        button.className = "model-choice";
        const selected = model.reference === active?.reference;
        button.setAttribute("aria-pressed", String(selected));
        button.disabled = pending;
        const name = document.createElement("span");
        name.textContent = model.name;
        const protocol = document.createElement("small");
        protocol.textContent = ({ gemini: "Gemini", openai_chat: "Chat Completions", openai_responses: "Responses", anthropic: "Anthropic" })[model.protocol] || "";
        if (view.model_catalog.filter(({ name }) => name === model.name).length > 1) {
          protocol.textContent = [protocol.textContent, model.reference].filter(Boolean).join(" · ");
        }
        const check = document.createElement("span");
        check.className = "choice-check";
        check.setAttribute("aria-hidden", "true");
        check.textContent = selected ? "✓" : "";
        button.append(name, protocol, check);
        button.addEventListener("click", () => {
          if (selected) showList(false);
          else void update({ type: "model", name: model.reference });
        });
        options.append(button);
      }
    }

    function render() {
      if (!current) return;
      const { view, pending, error } = current.state;
      const active = activeModel(view);
      const name = active?.name || view?.model || "选择模型";
      const effective = effortValue(view);
      const actual = view?.effort_source === "session" && !view.effort ? "省略" : labels[effective] ?? effective;
      byId("model-trigger-name").textContent = name;
      byId("model-card-name").textContent = name;
      byId("model-trigger-level").textContent = pending ? "…" : view ? actual : "";
      details.dataset.effort = effective;
      currentScale = choices(active);
      slider.max = String(Math.max(1, currentScale.length - 1));
      slider.disabled = pending || currentScale.length < 2;
      reset.disabled = pending || view?.effort_source !== "session";
      switchButton.disabled = pending || !view?.model_catalog?.length;
      byId("effort-control").hidden = currentScale.length < 2;
      byId("effort-scale").hidden = currentScale.length < 2;
      slider.value = String(Math.max(0, currentScale.indexOf(effective)));
      byId("effort-ticks").replaceChildren(...currentScale.map(() => document.createElement("span")));
      byId("effort-scale").textContent = currentScale.map((value) => labels[value]).join("　");
      paintCaption(Number(slider.value));
      if (showingList) renderChoices(view, active, pending);
      const status = byId("model-status");
      status.dataset.kind = error ? "error" : "";
      status.textContent = error || (pending ? "等待 ZiAgent 确认…" : !host ? "评审样例" : !view ? "未连接会话" : !showingList && currentScale.length < 2
        ? "此模型未声明可调档位"
        : !showingList && view.effort && view.effort_source !== "session" ? "沿用模型或全局设置" : "");
      status.hidden = !status.textContent;
    }

    async function read(context) {
      try {
        context.state.view = await host.read(context.key);
      } catch (error) {
        context.state.error = error.message || "无法读取 ZiAgent 会话";
      } finally {
        context.state.pending = false;
        if (current.state === context.state) render();
      }
    }

    async function update(command) {
      const context = current;
      if (context.state.pending) return;
      context.state.pending = true;
      context.state.error = "";
      render();
      let changed = false;
      try {
        if (host) {
          await host.command(context.key, command);
          context.state.view = await host.read(context.key);
        } else {
          context.state.view = demoCommand(context.state.view, command);
        }
        changed = true;
      } catch (error) {
        context.state.error = error.message || "切换失败";
        if (host) {
          try { context.state.view = await host.read(context.key); } catch { /* Keep the last confirmed snapshot. */ }
        }
      } finally {
        context.state.pending = false;
        if (current.state === context.state) {
          if (changed && command.type === "model") showList(false, details.open);
          else render();
        }
      }
    }

    slider.addEventListener("input", () => paintCaption(Number(slider.value), true));
    slider.addEventListener("change", () => void update({ type: "effort", value: currentScale[Number(slider.value)] }));
    reset.addEventListener("click", () => void update({ type: "effort", value: "inherit" }));
    switchButton.addEventListener("click", () => showList(true));
    byId("model-back").addEventListener("click", () => showList(false));
    details.addEventListener("toggle", () => {
      if (!details.open) showList(false, false);
    });
    document.addEventListener("click", (event) => {
      if (details.open && !event.composedPath().includes(details)) details.open = false;
    });
    document.addEventListener("keydown", (event) => {
      if (event.key !== "Escape" || !details.open || !details.contains(event.target)) return;
      event.stopImmediatePropagation();
      if (showingList) showList(false);
      else {
        details.open = false;
        details.querySelector("summary").focus();
      }
    });

    return {
      activate(key, state) {
        current = { key, state };
        details.open = false;
        showingList = false;
        byId("model-effort-view").hidden = false;
        byId("model-list-view").hidden = true;
        if (!host) state.view ??= demoView();
        else if (!state.pending) {
          state.pending = true;
          state.error = "";
          void read(current);
        }
        render();
      },
    };
  }

  window.ZiModels = { bind, createHost };
})();
