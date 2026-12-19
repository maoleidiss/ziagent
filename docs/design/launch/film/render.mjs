import { spawn } from "node:child_process";
import { once } from "node:events";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const directory = dirname(fileURLToPath(import.meta.url));
const args = process.argv.slice(2);
const previewMode = args[0] === "--check";
const browserPath = args[previewMode ? 1 : 0];
const output = resolve(args[previewMode ? 2 : 1] || join(directory, "ZiAgent-Launch.mp4"));
if (!browserPath) throw new Error("Pass the Chromium or Chrome executable path.");
const profile = await mkdtemp(join(tmpdir(), "ziagent-film-"));
const width = 1920, height = 1080, fps = 30, seconds = 43;
const browser = spawn(browserPath, [
  "--headless", "--disable-gpu", "--hide-scrollbars", "--no-first-run",
  "--remote-debugging-port=0", `--user-data-dir=${profile}`, "about:blank"
], { windowsHide: true, stdio: "ignore" });
let connection, encoder, socket;
try {
  const portFile = join(profile, "DevToolsActivePort");
  let port;
  for (let attempt = 0; attempt < 80 && !port; attempt++) {
    try { [port] = (await readFile(portFile, "utf8")).split(/\r?\n/); }
    catch { await new Promise(wait => setTimeout(wait, 125)); }
  }
  if (!port) throw new Error("Chromium did not publish its local DevTools port.");
  const targets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
  socket = new WebSocket(targets.find(target => target.type === "page").webSocketDebuggerUrl);
  await once(socket, "open");
  let nextId = 0;
  const requests = new Map();
  socket.addEventListener("message", ({ data }) => {
    const { id, error, result } = JSON.parse(data);
    const request = requests.get(id);
    if (!request) return;
    requests.delete(id);
    if (error) request.reject(new Error(error.message));
    else request.resolve(result);
  });
  connection = (method, params = {}) => new Promise((resolveResult, reject) => {
    const id = ++nextId;
    requests.set(id, { resolve: resolveResult, reject });
    socket.send(JSON.stringify({ id, method, params }));
  });
  await connection("Page.enable");
  const isMovie = !previewMode;
  const viewport = isMovie ? { width, height } : { width: 1440, height: 960 };
  const setViewport = (size, mobile) => connection("Emulation.setDeviceMetricsOverride", {
    ...size, deviceScaleFactor: 1, mobile
  });
  await setViewport(viewport, false);
  const path = isMovie ? join(directory, "index.html") : args[3];
  const page = pathToFileURL(resolve(path));
  if (isMovie) page.search = "render";
  await connection("Page.navigate", { url: page.href });
  const evaluate = async (expression) => {
    const result = await connection("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true });
    if (result.exceptionDetails) throw new Error(result.exceptionDetails.exception?.description || result.exceptionDetails.text);
    return result.result.value;
  };
  for (let attempt = 0; attempt < 50; attempt++) {
    if (await evaluate("document.readyState === 'complete' && location.protocol === 'file:'")) break;
    await new Promise(wait => setTimeout(wait, 100));
  }
  const screen = async (format, quality) => Buffer.from((await connection("Page.captureScreenshot", { format, quality })).data, "base64");
  if (!isMovie) {
    const mode = args[4] || "site";
    if (mode === "film") {
      for (const t of [2, 6, 10, 13, 18, 25, 32, 39]) {
        await evaluate(`setFilmTime(${t})`);
        await writeFile(join(output, `film-${t}.jpg`), await screen("jpeg", 89));
      }
    } else {
      for (const size of [viewport, { width: 390, height: 844 }]) {
        await setViewport(size, size.width < 500);
        await evaluate("scrollTo(0,0)");
        const metrics = await evaluate("({width: innerWidth, content: document.documentElement.scrollWidth, images: [...document.images].filter(x => x.complete && !x.naturalWidth).map(x => x.getAttribute('src'))})");
        if (metrics.width !== metrics.content || metrics.images.length) throw new Error(JSON.stringify(metrics));
        await writeFile(join(output, `site-${size.width}.jpg`), await screen("jpeg", 90));
      }
      await evaluate("document.querySelector('#tab-tools').click()");
      if (!await evaluate("document.querySelector('#demo-image').getAttribute('src').endsWith('desktop-tools.webp')")) throw new Error("Demo tabs did not switch the screenshot.");
      await evaluate("document.querySelector('#tab-tools').dispatchEvent(new KeyboardEvent('keydown', {key: 'ArrowRight'}))");
      if (!await evaluate("document.querySelector('#tab-result').getAttribute('aria-selected') === 'true'")) throw new Error("Demo tabs did not respond to keyboard input.");
    }
  } else {
    await evaluate("Promise.all([document.fonts.ready, ...[...document.images].map(img => img.decode())])");
    const score = resolve(args[2] || join(directory, "score.wav"));
    encoder = spawn("ffmpeg", [
      "-hide_banner", "-loglevel", "warning", "-y", "-f", "image2pipe", "-framerate", String(fps),
      "-c:v", "mjpeg", "-i", "pipe:0", "-i", score, "-c:v", "libx264",
      "-preset", "fast", "-crf", "18", "-pix_fmt", "yuv420p", "-c:a", "aac",
      "-b:a", "192k", "-movflags", "+faststart", "-t", String(seconds), output
    ], { stdio: ["pipe", "ignore", "inherit"], windowsHide: true });
    const finished = once(encoder, "exit");
    for (let frame = 0; frame < fps * seconds; frame++) {
      await evaluate(`setFilmTime(${frame / fps})`);
      if (!encoder.stdin.write(await screen("jpeg", 91))) await once(encoder.stdin, "drain");
      if (frame % 150 === 0) console.log(`Rendered ${Math.round(frame / fps)}s / ${seconds}s`);
    }
    encoder.stdin.end();
    const [code] = await finished;
    if (code !== 0) throw new Error(`FFmpeg exited with ${code}`);
  }
} finally {
  encoder?.stdin.destroy();
  socket?.close();
  browser.kill();
  await rm(profile, { recursive: true, force: true, maxRetries: 6, retryDelay: 200 }).catch(() => {});
}
