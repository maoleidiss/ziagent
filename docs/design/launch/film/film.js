const stage = document.querySelector("#stage");
const frames = [...document.querySelectorAll(".frame")];
const duration = 43;
const timeline = document.querySelector("#timeline");
const timestamp = document.querySelector("#timestamp");
const play = document.querySelector("#play");
const runningShots = [...document.querySelectorAll(".capture img")];
const runStep = document.querySelector("#run-step");
const log = document.querySelector("#film-log");
const hold = value => Math.max(0, Math.min(1, value));
const out = value => 1 - (1 - hold(value)) ** 3;
const renderMode = new URL(location.href).searchParams.has("render");
if (renderMode) document.documentElement.classList.add("render");

let time = 0;
let playing = false;
let origin = 0;
window.setFilmTime = (position) => {
  time = Math.max(0, Math.min(duration, position));
  for (const frame of frames) {
    const start = Number(frame.dataset.start);
    const end = Number(frame.dataset.end);
    const active = time >= start && (time < end || time === duration && end === duration);
    frame.toggleAttribute("data-visible", active);
    frame.setAttribute("aria-hidden", String(!active));
    if (!active) continue;
    const elapsed = time - start;
    const enter = out(elapsed / 0.85);
    const text = frame.querySelector(".center, .film-text");
    text.style.transform = `translateY(${(1 - enter) * 30}px)`;
    text.style.opacity = enter;
    const accent = frame.querySelector(".macro, .z-macro, .portrait");
    if (accent) accent.style.scale = 1 + Math.min(elapsed, 8) * 0.006;
    if (frame.classList.contains("run")) {
      const index = elapsed < 2.8 ? 0 : elapsed < 5.85 ? 1 : 2;
      runStep.textContent = ["输入愿望", "读取笔记并写文件", "清单已写入"][index];
      runningShots.forEach((image, i) => {
        image.style.opacity = Number(i === index);
        image.style.transform = `scale(${1 + 0.007 * (elapsed % 3)})`;
      });
      frame.querySelector(".capture").style.transform = `translateX(${(1 - enter) * 80}px)`;
    }
    if (frame.classList.contains("engine")) {
      for (const [i, fact] of [...frame.querySelectorAll(".engine-facts > div")].entries()) {
        fact.style.opacity = out((elapsed - 0.42 - i * 0.18) / 0.55);
      }
    }
    if (frame.classList.contains("memory")) {
      log.style.clipPath = `inset(0 0 ${(1 - hold((elapsed - .38) / 2.3)) * 100}% 0)`;
    }
  }
  if (!renderMode) {
    timeline.value = time;
    timestamp.value = `00:${Math.floor(time).toString().padStart(2, "0")} / 00:43`;
  }
};
function tick(now) {
  if (!playing) return;
  window.setFilmTime((now - origin) / 1000);
  if (time >= duration) {
    playing = false;
    play.textContent = "重播";
    return;
  }
  requestAnimationFrame(tick);
}
play.addEventListener("click", () => {
  playing = !playing;
  play.textContent = playing ? "暂停" : "播放";
  if (!playing) return;
  if (time >= duration) time = 0;
  origin = performance.now() - time * 1000;
  requestAnimationFrame(tick);
});
timeline.addEventListener("input", () => {
  window.setFilmTime(Number(timeline.value));
  origin = performance.now() - time * 1000;
});
window.setFilmTime(0.75);
log.textContent = window.ziEventLog;
