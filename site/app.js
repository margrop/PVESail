"use strict";

(() => {
  const $ = (selector) => document.querySelector(selector);
  const REPO = "margrop/PVESail";
  const CNB_REPO = "margrop/PVESail";
  const RELEASE_API = `https://api.github.com/repos/${REPO}/releases/latest`;
  const FALLBACK_LATEST_URL = new URL("latest.json", document.baseURI).href;
  const GITHUB_RELEASE_DOWNLOAD_BASE = `https://github.com/${REPO}/releases/download`;
  const CNB_RELEASE_DOWNLOAD_BASE = `https://cnb.cool/${CNB_REPO}/-/releases/download`;
  const PROBE_TARGET = `https://raw.githubusercontent.com/${REPO}/main/LICENSE`;
  const PROBE_MARKER = "GNU GENERAL PUBLIC LICENSE";

  const RELEASE_TIMEOUT_MS = 4500;
  const GEO_TIMEOUT_MS = 3500;
  const PROXY_TIMEOUT_MS = 5000;
  const CACHE_KEY = "pvesail-latest-release-v1";
  const CACHE_MS = 10 * 60 * 1000;
  const GEO_CACHE_KEY = "pvesail-download-geo";
  const GEO_CACHE_MS = 30 * 60 * 1000;
  const SOURCE_CACHE_KEY = "pvesail-download-auto-source-v1";
  const SOURCE_CACHE_MS = 10 * 60 * 1000;
  const SOURCE_PREFERENCE_KEY = "pvesail-download-source-preference";

  const SOURCES = {
    auto: { id: "auto", name: "自动选择（中国大陆优先 CNB）", prefix: "" },
    cnb: { id: "cnb", name: "CNB 国内加速", prefix: "" },
    github: { id: "github", name: "GitHub 原版", prefix: "" },
    ghfast: { id: "ghfast", name: "ghfast.top", prefix: "https://ghfast.top/" },
    ghproxy: { id: "ghproxy", name: "gh-proxy.net", prefix: "https://gh-proxy.net/" },
    llkk: { id: "llkk", name: "gs.llkk.cc", prefix: "https://gs.llkk.cc/" },
  };
  const PROXY_SOURCE_IDS = ["ghfast", "ghproxy", "llkk"];

  const command = $("#cmd");
  const report = $("#report");
  const copy = $("#copy");
  const sourceSelect = $("#source");
  const sourceStatus = $("#source-status");
  const defaultOnline = command.textContent;
  const defaultHint = $("#hint").textContent;
  const tagMatch = ($(".tag")?.textContent || "").match(/v\d+\.\d+\.\d+/);

  let offline = false;
  let currentTag = tagMatch ? tagMatch[0] : "";
  let selectedSourceId = "auto";
  let activeSourceId = "github";
  let sourceDecision = 0;

  function hasSource(id) {
    return typeof id === "string" && Object.prototype.hasOwnProperty.call(SOURCES, id);
  }

  function sourceName(id) {
    return hasSource(id) ? SOURCES[id].name : SOURCES.github.name;
  }

  function setSourceStatus(message) {
    if (sourceStatus) sourceStatus.textContent = message;
  }

  function readStorage(storage, key) {
    try {
      return JSON.parse(storage.getItem(key) || "null");
    } catch {
      return null;
    }
  }

  function writeStorage(storage, key, value) {
    try {
      storage.setItem(key, JSON.stringify(value));
    } catch {
      // 隐私模式或存储受限时忽略
    }
  }

  function readSourcePreference() {
    try {
      const value = localStorage.getItem(SOURCE_PREFERENCE_KEY);
      return hasSource(value) ? value : "auto";
    } catch {
      return "auto";
    }
  }

  function saveSourcePreference(value) {
    try {
      localStorage.setItem(SOURCE_PREFERENCE_KEY, value);
    } catch {
      // 无法持久化时仅当前页生效
    }
  }

  function buildAssetUrl(sourceId, tag, fileName) {
    if (!tag) return fileName;
    if (sourceId === "cnb") {
      return `${CNB_RELEASE_DOWNLOAD_BASE}/${tag}/${fileName}`;
    }
    const directUrl = `${GITHUB_RELEASE_DOWNLOAD_BASE}/${tag}/${fileName}`;
    const source = hasSource(sourceId) ? SOURCES[sourceId] : SOURCES.github;
    return source.prefix ? source.prefix + directUrl : directUrl;
  }

  function buildOnlineCommand(sourceId, withReport) {
    const sourceArg = sourceId === "cnb" || PROXY_SOURCE_IDS.includes(sourceId) ? ` --source ${sourceId}` : "";
    const reportArg = withReport ? " --report" : "";
    return defaultOnline + sourceArg + reportArg;
  }

  function applyDownloadLinks() {
    document.querySelectorAll("[data-asset]").forEach((link) => {
      const fileName = link.dataset.asset;
      if (!fileName) return;
      link.href = buildAssetUrl(activeSourceId, currentTag, fileName);
      link.dataset.downloadSource = activeSourceId;
    });
  }

  function render() {
    report.closest("label").hidden = offline;
    $("#hint").textContent = offline
      ? "下载离线包和 SHA256SUMS，传到节点的同一空目录。在该目录以 root 校验并安装。"
      : defaultHint;
    command.textContent = offline
      ? "grep '  pvesail-offline.tar.gz$' SHA256SUMS | sha256sum -c - && tar -xzf pvesail-offline.tar.gz && bash install.sh --offline"
      : buildOnlineCommand(activeSourceId, report.checked);
    copy.textContent = "复制命令";
    applyDownloadLinks();
  }

  function applyDownloadSource(sourceId) {
    activeSourceId = hasSource(sourceId) && sourceId !== "auto" ? sourceId : "github";
    render();
  }

  async function fetchJsonWithTimeout(url, timeoutMs, headers = { Accept: "application/json" }) {
    const controller = new AbortController();
    const timeout = setTimeout(() => controller.abort(), timeoutMs);
    try {
      const response = await fetch(url, {
        headers,
        mode: "cors",
        credentials: "omit",
        cache: "no-store",
        signal: controller.signal,
      });
      if (!response.ok) throw new Error(`HTTP ${response.status}`);
      return await response.json();
    } finally {
      clearTimeout(timeout);
    }
  }

  async function loadLatestTag() {
    const cached = readStorage(sessionStorage, CACHE_KEY);
    if (cached && Date.now() - cached.time < CACHE_MS && cached.tag) {
      return cached.tag;
    }
    try {
      const data = await fetchJsonWithTimeout(RELEASE_API, RELEASE_TIMEOUT_MS, {
        Accept: "application/vnd.github+json",
      });
      const tag = String(data.tag_name || "").trim();
      if (/^v\d+\.\d+\.\d+$/.test(tag)) {
        writeStorage(sessionStorage, CACHE_KEY, { time: Date.now(), tag });
        return tag;
      }
    } catch {
      // GitHub API 不可达或超时时降级读取本站 latest.json
    }
    try {
      const response = await fetch(FALLBACK_LATEST_URL, { headers: { Accept: "application/json" } });
      if (response.ok) {
        const data = await response.json();
        const raw = String(data.tag || data.version || "").trim();
        const tag = raw.startsWith("v") ? raw : raw ? `v${raw}` : "";
        if (/^v\d+\.\d+\.\d+$/.test(tag)) {
          writeStorage(sessionStorage, CACHE_KEY, { time: Date.now(), tag });
          return tag;
        }
      }
    } catch {
      // 保留页面内置版本号
    }
    return currentTag;
  }

  async function detectCountry() {
    const cached = readStorage(sessionStorage, GEO_CACHE_KEY);
    if (cached && Date.now() - cached.time < GEO_CACHE_MS) return cached;
    const endpoints = [
      { url: "https://ipwho.is/", getCode: (data) => data && data.success !== false && data.country_code },
      { url: "https://ipinfo.io/json", getCode: (data) => data && data.country },
    ];
    for (const endpoint of endpoints) {
      try {
        const data = await fetchJsonWithTimeout(endpoint.url, GEO_TIMEOUT_MS);
        const countryCode = String(endpoint.getCode(data) || "").trim().toUpperCase();
        if (!countryCode) continue;
        const result = { time: Date.now(), countryCode, isChina: countryCode === "CN" };
        writeStorage(sessionStorage, GEO_CACHE_KEY, result);
        return result;
      } catch {
        // 当前服务不可用时尝试备用服务
      }
    }
    return null;
  }

  async function probeCnbSource() {
    const started = typeof performance !== "undefined" && performance.now ? performance.now() : Date.now();
    const controller = new AbortController();
    const timeout = setTimeout(() => controller.abort(), PROXY_TIMEOUT_MS);
    try {
      // CNB 对带 Origin 的跨域 CORS fetch 返回 403，而浏览器直接下载与 curl 无 Origin 会直接 302 至 asset.cnb.cool；
      // 因此采用 no-cors 探测 cnb.cool 连通性与延迟，连通即优先启用官方 CNB 国内主线路。
      await fetch("https://cnb.cool/favicon.ico", {
        mode: "no-cors",
        credentials: "omit",
        cache: "no-store",
        signal: controller.signal,
      });
      const ended = typeof performance !== "undefined" && performance.now ? performance.now() : Date.now();
      return { id: "cnb", latency: Math.max(1, Math.round(ended - started)) };
    } finally {
      clearTimeout(timeout);
    }
  }

  async function probeSource(sourceId) {
    const source = SOURCES[sourceId];
    const started = typeof performance !== "undefined" && performance.now ? performance.now() : Date.now();
    const controller = new AbortController();
    const timeout = setTimeout(() => controller.abort(), PROXY_TIMEOUT_MS);
    try {
      const response = await fetch(source.prefix + PROBE_TARGET, {
        mode: "cors",
        credentials: "omit",
        cache: "no-store",
        redirect: "follow",
        signal: controller.signal,
      });
      if (!response.ok) throw new Error(`Proxy ${response.status}`);
      const body = await response.text();
      if (!body.trimStart().startsWith(PROBE_MARKER)) throw new Error("Proxy probe mismatch");
      const ended = typeof performance !== "undefined" && performance.now ? performance.now() : Date.now();
      return { id: sourceId, latency: Math.max(1, Math.round(ended - started)) };
    } finally {
      clearTimeout(timeout);
    }
  }

  async function chooseChinaSource(tag) {
    const cached = readStorage(sessionStorage, SOURCE_CACHE_KEY);
    if (
      cached
      && Date.now() - cached.time < SOURCE_CACHE_MS
      && cached.tag === tag
      && hasSource(cached.sourceId)
      && cached.sourceId !== "auto"
      && cached.sourceId !== "github"
    ) {
      return cached;
    }
    try {
      const cnb = await probeCnbSource();
      const chosen = { time: Date.now(), tag, sourceId: cnb.id, latency: cnb.latency };
      writeStorage(sessionStorage, SOURCE_CACHE_KEY, chosen);
      return chosen;
    } catch {
      // cnb.cool 不可达时自动回退第三方 GitHub 加速线路测速
    }
    const results = await Promise.allSettled(PROXY_SOURCE_IDS.map((id) => probeSource(id)));
    const valid = results
      .filter((result) => result.status === "fulfilled")
      .map((result) => result.value)
      .sort((a, b) => a.latency - b.latency);
    if (!valid.length) return null;
    const chosen = { time: Date.now(), tag, sourceId: valid[0].id, latency: valid[0].latency };
    writeStorage(sessionStorage, SOURCE_CACHE_KEY, chosen);
    return chosen;
  }

  async function resolveAutoSource(token, tag) {
    setSourceStatus("正在识别地区并检测下载线路…");
    const geo = await detectCountry();
    if (token !== sourceDecision || selectedSourceId !== "auto") return;
    if (!geo) {
      applyDownloadSource("github");
      setSourceStatus("未能识别地区，当前使用 GitHub 原版。");
      return;
    }
    if (!geo.isChina) {
      applyDownloadSource("github");
      setSourceStatus("检测到非中国大陆地区，当前使用 GitHub 原版。");
      return;
    }
    const chosen = await chooseChinaSource(tag);
    if (token !== sourceDecision || selectedSourceId !== "auto") return;
    if (!chosen) {
      applyDownloadSource("github");
      setSourceStatus("暂未检测到可用加速线路，当前使用 GitHub 原版。");
      return;
    }
    applyDownloadSource(chosen.sourceId);
    const latency = chosen.latency ? `（约 ${chosen.latency} ms）` : "";
    setSourceStatus(`检测到中国大陆地区，已自动切换至 ${sourceName(chosen.sourceId)}${latency}。`);
  }

  document.querySelectorAll("[data-kind]").forEach((button) => {
    button.onclick = () => {
      document.querySelectorAll("[data-kind]").forEach((item) => {
        item.setAttribute("aria-pressed", String(item === button));
      });
      offline = button.dataset.kind === "offline";
      render();
    };
  });

  report.onchange = render;

  copy.onclick = async () => {
    try {
      await navigator.clipboard.writeText(command.textContent);
      copy.textContent = "已复制 ✓";
    } catch {
      const range = document.createRange();
      range.selectNodeContents(command);
      getSelection().removeAllRanges();
      getSelection().addRange(range);
      copy.textContent = "请手动复制";
    }
    setTimeout(() => {
      copy.textContent = "复制命令";
    }, 2300);
  };

  if (sourceSelect) {
    sourceSelect.onchange = () => {
      const next = hasSource(sourceSelect.value) ? sourceSelect.value : "auto";
      selectedSourceId = next;
      saveSourcePreference(next);
      sourceDecision += 1;
      if (next === "auto") {
        applyDownloadSource("github");
        void resolveAutoSource(sourceDecision, currentTag);
      } else {
        applyDownloadSource(next);
        setSourceStatus(`已手动选择：${sourceName(next)}。`);
      }
    };
  }

  if (location.hash === "#privacy") $("#privacy").open = true;
  report.checked = false;

  async function init() {
    selectedSourceId = readSourcePreference();
    if (sourceSelect) sourceSelect.value = selectedSourceId;
    render();
    currentTag = await loadLatestTag();
    if (selectedSourceId === "auto") {
      applyDownloadSource("github");
      sourceDecision += 1;
      void resolveAutoSource(sourceDecision, currentTag);
    } else {
      applyDownloadSource(selectedSourceId);
      setSourceStatus(`已手动选择：${sourceName(selectedSourceId)}。`);
    }
  }

  void init();
})();
