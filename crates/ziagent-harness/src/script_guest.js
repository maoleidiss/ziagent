// PTC JS 编排 guest：tools / ALL_TOOLS / mapLimit / batch / chain / skills / text / notify / image / store / load / exit；执行与事实属于宿主。
(() => {
  const MAX_QUEUED = 4096;
  const MAX_SINGLE_ARG_BYTES = 2 * 1024 * 1024;
  const MAX_PENDING_BYTES = 16 * 1024 * 1024;
  const MAX_STORE_VALUE_CHARS = 256 * 1024;
  const MAX_STORE_TOTAL_CHARS = 1024 * 1024;
  const pending = new Map();
  const queue = [];
  let serial = 0, active = 0, pendingBytes = 0, rootFinished = false, rootError = null;
  const emit = value => __zi_emit(JSON.stringify(value));
  // 回显来源标记:工具结果在 resolve 时登记出处,text(结果) 时带 _echoTool 交宿主做单工具回显预算(Read 豁免)。
  const echoByObject = new WeakMap();
  const echoByString = new Map();
  const registerEcho = (value, toolName) => { try { if (typeof value === 'string') { if (echoByString.size >= 128) echoByString.delete(echoByString.keys().next().value); echoByString.set(value, toolName); } else if (value && typeof value === 'object') echoByObject.set(value, toolName); } catch (e) {} };
  const echoTagFor = value => { try { if (typeof value === 'string') return echoByString.get(value); if (value && typeof value === 'object') return echoByObject.get(value); } catch (e) {} return undefined; };

  const toIdent = name => {
    let out = String(name).replace(/[^A-Za-z0-9_$]/g, '_');
    if (!out || /^[0-9]/.test(out)) out = '_' + out;
    return out;
  };
  const BUILTIN_ALIASES = Object.freeze({
    readFile: 'read',
    read_file: 'read',
    writeFile: 'write',
    write_file: 'write',
    editFile: 'edit',
    edit_file: 'edit',
    grep: 'search',
    rg: 'search',
    find: 'search',
    shell: 'bash',
    exec: 'bash',
    run: 'bash',
    terminal: 'bash',
  });
  const toolAliasMap = new Map();
  const syncTools = list => {
    toolAliasMap.clear();
    const next = [];
    for (const t of list) {
      if (!t || typeof t.name !== 'string') continue;
      toolAliasMap.set(t.name, t.name);
      const ident = toIdent(t.name);
      if (!toolAliasMap.has(ident)) toolAliasMap.set(ident, t.name);
      const entry = { name: t.name, ident, description: String(t.description || '') };
      if (typeof t.return_shape === 'string' && t.return_shape) {
        entry.return_shape = t.return_shape;
      }
      if (Array.isArray(t.required)) entry.required = Object.freeze(t.required.slice());
      next.push(Object.freeze(entry));
    }
    globalThis.ALL_TOOLS = Object.freeze(next);
  };
  try {
    const parsed = JSON.parse(__zi_all_tools);
    if (Array.isArray(parsed)) syncTools(parsed);
    else globalThis.ALL_TOOLS = Object.freeze([]);
  } catch {
    globalThis.ALL_TOOLS = Object.freeze([]);
  }
  try { globalThis.__RESUME__ = JSON.parse(__zi_resume); } catch { globalThis.__RESUME__ = null; }
  globalThis.__zi_sync_tools = raw => {
    try {
      const parsed = JSON.parse(raw);
      if (Array.isArray(parsed)) syncTools(parsed);
    } catch {}
  };
  // v16: 轻量签名发现——在脚本内即可列出全部可用工具的必填参数与返回形状，
  // 无需先经 tool_search load 全量 schema(那是模型回避 ptc 的恐惧成本之一)。
  globalThis.signatures = () =>
    (globalThis.ALL_TOOLS || []).map(t => ({
      name: t.name,
      ident: t.ident,
      required: t.required ? [...t.required] : [],
      return_shape: t.return_shape || null,
    }));

  let storeData = Object.create(null);
  let storeDirty = false;
  try {
    const rawStore = JSON.parse(__zi_store);
    if (rawStore && typeof rawStore === 'object' && !Array.isArray(rawStore)) {
      for (const [k, v] of Object.entries(rawStore)) storeData[k] = v;
    }
  } catch {}

  globalThis.load = key => {
    if (typeof key !== 'string' || !key) throw new Error('load(key) requires a non-empty string key');
    if (!(key in storeData)) return undefined;
    return JSON.parse(JSON.stringify(storeData[key]));
  };
  globalThis.store = (key, value) => {
    if (typeof key !== 'string' || !key) throw new Error('store(key, value) requires a non-empty string key');
    if (value === undefined) {
      if (key in storeData) {
        delete storeData[key];
        storeDirty = true;
      }
      return;
    }
    const serialized = JSON.stringify(value);
    if (typeof serialized !== 'string') throw new Error(`store("${key}") value is not JSON-serializable`);
    if (serialized.length > MAX_STORE_VALUE_CHARS) {
      throw new RangeError(`store("${key}") value length ${serialized.length} exceeds ${MAX_STORE_VALUE_CHARS} chars`);
    }
    const next = Object.assign(Object.create(null), storeData);
    next[key] = JSON.parse(serialized);
    let total = 0;
    for (const k of Object.keys(next)) total += k.length + JSON.stringify(next[k]).length;
    if (total > MAX_STORE_TOTAL_CHARS) {
      throw new RangeError(`total store size ${total} exceeds ${MAX_STORE_TOTAL_CHARS} chars`);
    }
    storeData = next;
    storeDirty = true;
  };

  class __ZiExit extends Error {
    constructor() { super('__ZI_EXIT__'); }
  }
  globalThis.exit = () => { throw new __ZiExit(); };

  globalThis.__zi_pending_count = () => pending.size;

  function pump() {
    while (active < __zi_parallel && queue.length) {
      const call = queue.shift();
      active++;
      try {
        emit({kind: 'call', id: call.id, name: call.name, arguments: call.arguments});
      } catch (error) {
        active--;
        const waiter = pending.get(call.id);
        if (waiter) {
          pendingBytes = Math.max(0, pendingBytes - waiter.bytes);
          pending.delete(call.id);
          waiter.reject(error);
        }
      }
    }
    if (rootFinished && ((pending.size === 0 && timers.size === 0) || rootError !== null)) {
      if (rootError === null && storeDirty) {
        try {
          const entries = {};
          for (const k of Object.keys(storeData)) entries[k] = storeData[k];
          emit({ kind: '__store__', entries });
        } catch (err) {
          rootError = String(err?.message || err);
        }
      }
      globalThis.__zi_finished = true;
      globalThis.__zi_error = rootError;
    }
  }
  const callTool = (realName, args) => new Promise((resolve, reject) => {
    if (args !== undefined && args !== null && (typeof args !== 'object' || Array.isArray(args))) {
      throw new Error('tool arguments must be a JSON object');
    }
    if (pending.size >= MAX_QUEUED) {
      throw new Error(`max ${MAX_QUEUED} queued tool calls reached; use mapLimit(items, fn, concurrency)`);
    }
    const payload = JSON.stringify(args ?? {});
    if (typeof payload !== 'string') {
      throw new Error('tool arguments are not JSON-serializable');
    }
    if (payload.length > MAX_SINGLE_ARG_BYTES) {
      throw new Error(`single tool arguments exceed ${MAX_SINGLE_ARG_BYTES} bytes; split into smaller calls`);
    }
    if (pendingBytes + payload.length > MAX_PENDING_BYTES) {
      throw new Error(`pending tool arguments exceed ${MAX_PENDING_BYTES} chars; use mapLimit/batch to stream waves`);
    }
    const id = ++serial;
    pendingBytes += payload.length;
    pending.set(id, {resolve, reject, bytes: payload.length, name: realName});
    queue.push({id, name: realName, arguments: JSON.parse(payload)});
    pump();
  });
  const normReadArgs = (input, forceRaw) => {
    const obj = typeof input === 'string' ? { path: input } : Object.assign({}, input ?? {});
    if (forceRaw) obj.raw = true;
    return obj;
  };
  const normBashArgs = input => typeof input === 'string' ? { command: input } : (input ?? {});
  const TOOL_HELPERS = ['readRaw', 'readJson', 'bashSafe', 'safeFetch', 'fetchJson', 'readArtifact', 'readArtifactText', 'checkpoint'];
  const allToolKeys = () => {
    const out = new Set(TOOL_HELPERS);
    if (Array.isArray(globalThis.ALL_TOOLS)) {
      for (const name of globalThis.ALL_TOOLS) {
        if (typeof name === 'string' && name) out.add(name);
      }
    }
    return Array.from(out);
  };
  globalThis.tools = new Proxy(Object.create(null), {
    ownKeys() {
      return allToolKeys();
    },
    has(_, name) {
      return typeof name === 'string' && allToolKeys().includes(name);
    },
    getOwnPropertyDescriptor(_, name) {
      if (typeof name !== 'string' || !allToolKeys().includes(name)) return undefined;
      return { enumerable: true, configurable: true, writable: false, value: globalThis.tools[name] };
    },
    get(_, name) {
      if (name === 'then' || typeof name !== 'string') return undefined;
      if (name === 'checkpoint') return value => callTool('__checkpoint', { value });
      if (name === 'readRaw') return input => callTool('read', normReadArgs(input, true));
      if (name === 'readJson') {
        return async input => {
          const text = await callTool('read', normReadArgs(input, true));
          if (typeof text !== 'string') return text;
          return JSON.parse(text);
        };
      }
      if (name === 'bashSafe') {
        return async input => {
          try {
            return await callTool('bash', normBashArgs(input));
          } catch (e) {
            if (e && typeof e === 'object' && e.result && typeof e.result === 'object') {
              return e.result;
            }
            return { ok: false, exit_code: null, status: 'failed', output: String(e?.message || e) };
          }
        };
      }
      if (name === 'safeFetch' || name === 'fetchJson') {
        const parseJson = name === 'fetchJson';
        return async (input, opts) => {
          const base = typeof input === 'string' ? { url: input } : Object.assign({}, input ?? {});
          const args = Object.assign(parseJson ? { format: 'text', max_chars: 100000 } : {}, base, opts ?? {});
          try {
            const res = await callTool('web_fetch', args);
            const obj = typeof res === 'string' ? (() => { try { return JSON.parse(res); } catch { return { content: res }; } })() : (res ?? {});
            if (!parseJson) return Object.assign({ ok: true, error: null }, obj);
            const raw = typeof obj.content === 'string' ? obj.content : '';
            if (obj.truncated) {
              return { ok: false, data: null, truncated: true, status: obj.status ?? null, len: raw.length, error: 'response truncated before valid JSON end; lower API limit or paginate' };
            }
            try {
              return { ok: true, data: JSON.parse(raw), truncated: false, status: obj.status ?? 200, error: null };
            } catch (pe) {
              return { ok: false, data: null, truncated: false, status: obj.status ?? null, preview: raw.slice(0, 300), error: String(pe?.message || pe) };
            }
          } catch (e) {
            return { ok: false, url: args.url ?? null, data: null, content: '', truncated: false, error: String(e?.message || e) };
          }
        };
      }
      if (name === 'readArtifact') {
        return async (input, opts) => {
          const base = typeof input === 'string' ? { ref: input } : Object.assign({}, input ?? {});
          const cfg = Object.assign({}, base, opts ?? {});
          const ref = cfg.ref;
          if (!ref) return { ok: false, text: '', error: 'readArtifact requires ref' };
          const maxChars = Math.max(1000, Math.min(1024 * 1024, Number(cfg.max_chars) || 512 * 1024));
          const chunk = Math.max(1000, Math.min(128000, Number(cfg.limit) || 64000));
          let cursor = Math.max(0, Number(cfg.cursor) || 0);
          let text = '', bytes = 0, truncated = false;
          try {
            while (text.length < maxChars) {
              const req = { ref, cursor, limit: Math.min(chunk, maxChars - text.length) };
              if (cfg.filter) req.filter = cfg.filter;
              const page = await callTool('artifact', req);
              if (page && page.artifact && page.artifact.reference) bytes = page.artifact.reference.bytes || bytes;
              text += String(page?.preview ?? '');
              if (page?.next_cursor === null || page?.next_cursor === undefined) break;
              cursor = page.next_cursor;
              if (text.length >= maxChars) { truncated = true; break; }
            }
            const out = { ok: true, ref, text, bytes, truncated, error: null };
            if (cfg.parseJson) {
              try { out.json = JSON.parse(text); } catch (pe) { out.parse_error = String(pe?.message || pe); }
            }
            return out;
          } catch (e) {
            return { ok: false, ref, text, bytes, truncated, error: String(e?.message || e) };
          }
        };
      }
      if (name === 'readArtifactText') {
        return async (input, opts) => {
          const out = await globalThis.tools.readArtifact(input, opts);
          if (!out || !out.ok) {
            throw new Error(String(out?.error || 'readArtifactText failed'));
          }
          return out.text;
        };
      }
      const mapped = toolAliasMap.get(name) || BUILTIN_ALIASES[name] || name;
      if (mapped === 'read') return input => callTool('read', normReadArgs(input, false));
      if (mapped === 'bash') return input => callTool('bash', normBashArgs(input));
      return args => callTool(mapped, args);
    }
  });
  globalThis.__zi_resolve = (id, ok, payload) => {
    const waiter = pending.get(id);
    if (!waiter) return;
    pending.delete(id);
    pendingBytes = Math.max(0, pendingBytes - waiter.bytes);
    active = Math.max(0, active - 1);
    const result = JSON.parse(payload);
    if (ok) { registerEcho(result, waiter.name); waiter.resolve(result); }
    else {
      const msg = typeof result === 'string' ? result : JSON.stringify(result);
      const error = new Error(msg);
      error.result = result;
      waiter.reject(error);
    }
    pump();
  };
  const safeValue = value => (value === undefined ? null : value);
  const timers = new Map();
  let timerId = 0;
  const scheduleTimer = (fn, millis) => {
    if (!Number.isSafeInteger(millis) || millis < 0 || millis > 3600000 || timers.size >= 128) {
      throw new Error('timer requires integer 0..=3600000 ms, max 128 timers');
    }
    const id = ++timerId;
    timers.set(id, fn);
    try {
      __zi_sleep(id, millis);
    } catch (error) {
      timers.delete(id);
      throw error;
    }
    return id;
  };
  globalThis.sleep = millis => {
    try {
      return new Promise(resolve => scheduleTimer(resolve, millis));
    } catch (error) {
      return Promise.reject(error);
    }
  };
  globalThis.setTimeout = (fn, millis = 0, ...args) => {
    if (typeof fn !== 'function') {
      throw new TypeError('setTimeout requires a callback function');
    }
    const delay = Math.max(0, Math.min(3600000, Math.trunc(Number(millis) || 0)));
    return scheduleTimer(() => fn(...args), delay);
  };
  globalThis.clearTimeout = id => {
    const num = Number(id);
    if (timers.delete(num)) {
      try {
        __zi_clear_timer(num);
      } catch {}
    }
  };
  globalThis.__zi_timer = id => {
    const cb = timers.get(id);
    timers.delete(id);
    if (cb) {
      try {
        cb();
      } catch (error) {
        if (rootError === null) {
          const msg = String(error?.message || error);
          const stack = error?.stack ? `\n${error.stack}` : '';
          rootError = `${error?.name ? `${error.name}: ` : ''}${msg}${stack}`;
        }
      }
    }
    pump();
  };
  globalThis.text = value => { const tag = echoTagFor(value); const ev = {kind: 'text', value: safeValue(value)}; if (tag) ev._echoTool = tag; emit(ev); };
  globalThis.notify = value => emit({kind: 'notify', value: safeValue(value)});
  globalThis.image = value => emit({kind: 'image', value: safeValue(value)});

  // 高吞吐有界并发流控辅助：轻松运行 200-1000+ 工具调用，不爆排队墙、不撑爆 JS 堆。
  globalThis.mapLimit = async (items, fn, limit = __zi_parallel) => {
    const list = Array.from(items ?? []);
    if (typeof fn !== 'function') throw new TypeError('mapLimit requires a callback function');
    if (list.length === 0) return [];
    const cap = Math.max(1, Math.min(list.length, Math.trunc(Number(limit) || __zi_parallel || 16)));
    if (list.length <= cap) {
      return Promise.all(list.map((item, idx) => fn(item, idx)));
    }
    const out = new Array(list.length);
    let cursor = 0;
    const workers = new Array(cap);
    for (let w = 0; w < cap; w++) {
      workers[w] = (async () => {
        while (true) {
          const idx = cursor++;
          if (idx >= list.length) break;
          out[idx] = await fn(list[idx], idx);
        }
      })();
    }
    await Promise.all(workers);
    return out;
  };
  // Bounded all-settled: preserve input order and keep working after a bad item.
  globalThis.mapSettled = async (items, fn, limit = __zi_parallel) => {
    if (typeof fn !== 'function') throw new TypeError('mapSettled requires a callback function');
    return globalThis.mapLimit(items, async (item, idx) => {
      try {
        return {status: 'fulfilled', value: await fn(item, idx)};
      } catch (error) {
        if (error instanceof __ZiExit) throw error;
        return {status: 'rejected', reason: String(error?.message || error)};
      }
    }, limit);
  };
  globalThis.batch = async (items, size, fn) => {
    const list = Array.from(items ?? []);
    if (typeof fn !== 'function') throw new TypeError('batch requires a callback function');
    const step = Math.max(1, Math.trunc(Number(size) || __zi_parallel || 16));
    const out = [];
    for (let i = 0; i < list.length; i += step) {
      out.push(await fn(list.slice(i, i + step), i));
    }
    return out;
  };

  // 可执行进化技能注册表（CompiledPtcSkill）：由宿主按需注入 `__zi_skills`，脚本中 `await skills.<name>(params)` 一行直调。
  const compiledSkills = new Map();
  try {
    if (typeof __zi_skills === 'string' && __zi_skills) {
      const list = JSON.parse(__zi_skills);
      if (Array.isArray(list)) {
        for (const s of list) {
          if (s && typeof s.name === 'string' && typeof s.code === 'string') {
            compiledSkills.set(s.name, s);
            const ident = toIdent(s.name);
            if (!compiledSkills.has(ident)) compiledSkills.set(ident, s);
          }
        }
      }
    }
  } catch {}
  const AsyncFunctionCtor = Object.getPrototypeOf(async function () {}).constructor;
  globalThis.ALL_SKILLS = Object.freeze(
    Array.from(new Set(compiledSkills.values())).map(s =>
      Object.freeze({ name: s.name, ident: toIdent(s.name), description: String(s.description || '') })
    )
  );
  const skillKeys = () =>
    Array.from(new Set(Array.from(compiledSkills.values()).map(s => toIdent(s.name))));
  const makeSkillCaller = spec => async (skillInputs = {}) => {
    const p = skillInputs ?? {};
    const fn = new AsyncFunctionCtor('params', 'inputs', 'args', '"use strict";\n' + spec.code);
    try {
      const res = await fn(p, p, p);
      try { emit({ kind: '__skill_used__', skill_id: spec.name, ok: true }); } catch {}
      return res;
    } catch (err) {
      try { emit({ kind: '__skill_used__', skill_id: spec.name, ok: false }); } catch {}
      throw err;
    }
  };
  globalThis.skills = new Proxy(Object.create(null), {
    ownKeys() {
      return skillKeys();
    },
    has(_, name) {
      return typeof name === 'string' && compiledSkills.has(name);
    },
    getOwnPropertyDescriptor(_, name) {
      if (typeof name !== 'string' || !compiledSkills.has(name)) return undefined;
      return {
        enumerable: true,
        configurable: true,
        writable: false,
        value: makeSkillCaller(compiledSkills.get(name)),
      };
    },
    get(_, name) {
      if (name === 'then' || typeof name !== 'string') return undefined;
      const spec = compiledSkills.get(name);
      if (!spec) return undefined;
      return makeSkillCaller(spec);
    }
  });

  // HarnessMM Guarded Execution Graph (EDG + GDR + CCS):
  // chain(steps, opts?) executes sequential steps or parallel stages (array of steps) via tools.<name>(),
  // checks public-receipt guards between steps, and returns structured receipts with automatic fallback on guard failure.
  const extractStatusAndCode = res => {
    let obj = res;
    if (typeof obj === 'string' && obj.startsWith('{')) {
      try { obj = JSON.parse(obj); } catch {}
    }
    if (!obj || typeof obj !== 'object') return { obj: null, exitCode: undefined, status: undefined };
    const exitCode = typeof obj.exit_code === 'number'
      ? obj.exit_code
      : (obj.job && typeof obj.job.exit_code === 'number' ? obj.job.exit_code : undefined);
    const status = typeof obj.status === 'string'
      ? obj.status
      : (obj.job && typeof obj.job.status === 'string' ? obj.job.status : undefined);
    return { obj, exitCode, status };
  };
  const defaultReceiptGuard = res => {
    const { obj, exitCode, status } = extractStatusAndCode(res);
    if (obj) {
      if (typeof exitCode === 'number' && exitCode !== 0) {
        return { ok: false, reason: `exit_code=${exitCode}` };
      }
      if (obj.ok === false || obj.is_error === true) {
        return { ok: false, reason: String(obj.error || obj.message || 'tool reported ok=false') };
      }
      if (status === 'failed' || status === 'error' || status === 'timed_out' || status === 'cancelled') {
        return { ok: false, reason: String(obj.error || `status=${status}`) };
      }
    }
    return { ok: true };
  };
  const compactReceipt = res => {
    if (res === null || res === undefined) return { ok: true };
    if (typeof res === 'string') return { ok: true, chars: res.length, preview: res.slice(0, 160) };
    if (typeof res !== 'object') return { ok: true, value: res };
    const { exitCode, status } = extractStatusAndCode(res);
    const r = { ok: defaultReceiptGuard(res).ok };
    if (typeof exitCode === 'number') r.exit_code = exitCode;
    if (typeof status === 'string') r.status = status;
    if (typeof res.path === 'string') r.path = res.path;
    if (typeof res.total === 'number') r.total = res.total;
    if (typeof res.count === 'number') r.count = res.count;
    if (res.artifact && typeof res.artifact === 'object' && res.artifact.id) r.artifact_id = res.artifact.id;
    return r;
  };
  globalThis.chain = async (steps, opts = {}) => {
    if (!Array.isArray(steps) || steps.length === 0) {
      throw new Error('chain(steps) requires a non-empty array of step objects or parallel stage arrays');
    }
    const t0 = Date.now();
    const ctx = { results: Object.create(null), receipts: Object.create(null), prev: undefined, inputs: opts?.inputs ?? {} };
    const flatTotal = steps.reduce((n, s) => n + (Array.isArray(s) ? s.length : 1), 0);
    let completed = 0;
    let failedStep = null;
    let failReason = null;

    const runOne = async (spec, fallbackId) => {
      if (!spec || typeof spec !== 'object' || typeof spec.tool !== 'string' || !spec.tool) {
        throw new Error(`chain step "${fallbackId}" requires a non-empty string "tool"`);
      }
      const stepId = typeof spec.id === 'string' && spec.id ? spec.id : fallbackId;
      const maxRetries = Number.isInteger(spec.retries) && spec.retries > 0 ? Math.min(spec.retries, 5) : 0;
      const retryDelayMs = Number.isInteger(spec.retryDelayMs) && spec.retryDelayMs > 0 ? Math.min(spec.retryDelayMs, 10000) : 0;
      const execCall = async (toolName, argsSpec) => {
        const callArgs = typeof argsSpec === 'function' ? argsSpec(ctx.prev, ctx) : (argsSpec ?? {});
        try {
          return { res: await globalThis.tools[toolName](callArgs), err: null };
        } catch (e) {
          const err = String(e?.message || e);
          const res = e && typeof e === 'object' && 'result' in e ? e.result : { ok: false, error: err };
          return { res, err };
        }
      };
      const evalGuard = (res, err) => {
        if (err !== null) return { ok: false, reason: err };
        if (typeof spec.guard === 'function') {
          const g = spec.guard(res, ctx);
          return typeof g === 'boolean' ? { ok: g, reason: g ? undefined : 'guard returned false' }
            : (g && typeof g === 'object' ? { ok: !!g.ok, reason: g.reason } : { ok: !!g });
        }
        return defaultReceiptGuard(res);
      };
      let res, err, guardRes, attempts = 0, usedFallback = false;
      for (let attempt = 0; attempt <= maxRetries; attempt++) {
        attempts++;
        ({ res, err } = await execCall(spec.tool, spec.args));
        guardRes = evalGuard(res, err);
        if (guardRes.ok) break;
        if (attempt < maxRetries && retryDelayMs > 0) await globalThis.sleep(retryDelayMs);
      }
      if (!guardRes.ok && spec.fallback && typeof spec.fallback === 'object' && typeof spec.fallback.tool === 'string') {
        usedFallback = true;
        ({ res, err } = await execCall(spec.fallback.tool, spec.fallback.args));
        guardRes = evalGuard(res, err);
      }
      ctx.results[stepId] = res;
      const rc = compactReceipt(res);
      rc.ok = !!guardRes.ok;
      if (attempts > 1) rc.attempts = attempts;
      if (usedFallback) rc.fallback = true;
      if (guardRes.reason) rc.reason = String(guardRes.reason);
      ctx.receipts[stepId] = rc;
      completed++;
      return { stepId, res, ok: !!guardRes.ok, reason: guardRes.reason, optional: !!spec.optional };
    };

    for (let i = 0; i < steps.length; i++) {
      const stage = steps[i];
      if (Array.isArray(stage)) {
        const outs = await globalThis.mapLimit(stage, (s, j) => runOne(s, `s${i}_${j}`), opts?.concurrency || __zi_parallel);
        ctx.prev = outs.map(o => o.res);
        const bad = outs.find(o => !o.ok && !o.optional);
        if (bad) {
          failedStep = bad.stepId;
          failReason = bad.reason || 'guard failed';
          break;
        }
      } else {
        const out = await runOne(stage, `s${i}`);
        ctx.prev = out.res;
        if (!out.ok && !out.optional) {
          failedStep = out.stepId;
          failReason = out.reason || 'guard failed';
          break;
        }
      }
    }

    const savedCalls = Math.max(0, completed - 1);
    const summary = {
      ok: failedStep === null,
      fallback_to_model: failedStep !== null,
      failed_step: failedStep,
      reason: failReason,
      steps_total: flatTotal,
      completed_steps: completed,
      skipped_steps: Math.max(0, flatTotal - completed),
      saved_model_calls: savedCalls,
      elapsed_ms: Math.max(0, Date.now() - t0),
    };
    emit({ kind: '__ccs__', event: summary });
    return Object.assign({}, summary, {
      results: Object.assign({}, ctx.results),
      receipts: Object.assign({}, ctx.receipts),
    });
  };
  const formatConsole = (...args) =>
    args.length <= 1
      ? safeValue(args[0])
      : args.map(a => (typeof a === 'string' ? a : JSON.stringify(a))).join(' ');
  globalThis.console = Object.freeze({
    log: (...args) => globalThis.text(formatConsole(...args)),
    info: (...args) => globalThis.text(formatConsole(...args)),
    warn: (...args) => globalThis.notify(formatConsole(...args)),
    error: (...args) => globalThis.notify(formatConsole(...args)),
  });
  globalThis.__zi_start = source => {
    let parsedInputs = {};
    try {
      const raw = JSON.parse(__zi_inputs);
      parsedInputs = raw === null || raw === undefined ? {} : raw;
    } catch (error) {
      rootError = String(error?.stack || error?.message || error);
      rootFinished = true;
      pump();
      return;
    }
    Promise.resolve()
      .then(() => new AsyncFunctionCtor('inputs', '"use strict";\n' + source)(parsedInputs))
      .then(value => {
        if (value !== undefined) globalThis.text(value);
      })
      .catch(error => {
        if (error instanceof __ZiExit) return;
        const msg = String(error?.message || error);
        const stack = error?.stack ? `\n${error.stack}` : '';
        let snippet = '';
        try {
          const stackText = String(error?.stack || '');
          const m =
            stackText.match(/<input>:(\d+)(?::(\d+))?/) ||
            stackText.match(/anonymous\s*\([^)]*:(\d+)(?::(\d+))?\)/) ||
            stackText.match(/:(\d+)(?::(\d+))?/);
          if (m && typeof source === 'string') {
            const rawLine = Number(m[1]);
            const srcLines = source.split(/\r?\n/);
            // AsyncFunction wrapper adds 2 leading lines ("async function anonymous(inputs) {\n\"use strict\";\n")
            const idx = Math.max(0, Math.min(srcLines.length - 1, rawLine - 3));
            const from = Math.max(0, idx - 1);
            const to = Math.min(srcLines.length, idx + 2);
            const ctx = srcLines
              .slice(from, to)
              .map((l, k) => `${from + k + 1}${from + k === idx ? ' >' : '  '}| ${l}`)
              .join('\n');
            if (ctx) snippet = `\nSource excerpt:\n${ctx}`;
          }
        } catch {}
        rootError = `${error?.name ? `${error.name}: ` : ''}${msg}${snippet}${stack}`;
      })
      .finally(() => {
        rootFinished = true;
        pump();
      });
  };
})();
