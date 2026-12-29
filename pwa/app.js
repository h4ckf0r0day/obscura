(() => {
  const $ = id => document.getElementById(id);
  const status = $("status");
  const connectPanel = $("connect-panel");
  const browserPanel = $("browser-panel");
  const wsUrl = $("ws-url");
  const address = $("address");
  const screen = $("screen");
  const waiting = $("waiting");
  const keyboardInput = $("keyboard-input");
  let socket;
  let nextId = 1;
  let targetId;
  let sessionId;
  let historyEntries = [];
  let historyIndex = -1;
  let frameWidth = 1280;
  let frameHeight = 720;
  const pending = new Map();
  let deferredPrompt;

  function setStatus(value) {
    status.textContent = value;
  }

  function send(method, params = {}, session = sessionId) {
    const id = nextId++;
    socket.send(JSON.stringify({ id, method, params, ...(session ? { sessionId: session } : {}) }));
    return new Promise((resolve, reject) => {
      pending.set(id, { resolve, reject });
    });
  }

  function closeSocket() {
    if (socket) socket.close();
    socket = null;
    sessionId = null;
    targetId = null;
    pending.forEach(({ reject }) => reject(new Error("Disconnected")));
    pending.clear();
    browserPanel.hidden = true;
    connectPanel.hidden = false;
    setStatus("Disconnected");
  }

  async function connect() {
    const url = wsUrl.value.trim();
    if (!url) return;
    setStatus("Connecting...");
    socket = new WebSocket(url);
    socket.onopen = async () => {
      try {
        const created = await send("Target.createTarget", { url: "about:blank" }, null);
        targetId = created.targetId;
        const attached = await send("Target.attachToTarget", { targetId, flatten: true }, null);
        sessionId = attached.sessionId;
        await send("Page.enable");
        await send("Runtime.enable");
        await send("Page.startScreencast", {
          format: "jpeg",
          quality: 72,
          maxWidth: 1280,
          maxHeight: 720,
          everyNthFrame: 1
        });
        connectPanel.hidden = true;
        browserPanel.hidden = false;
        setStatus("Connected");
        navigate("https://example.com");
      } catch (error) {
        setStatus(`Error: ${error.message}`);
        closeSocket();
      }
    };
    socket.onmessage = event => {
      const message = JSON.parse(event.data);
      if (message.id && pending.has(message.id)) {
        const { resolve, reject } = pending.get(message.id);
        pending.delete(message.id);
        message.error ? reject(new Error(message.error.message)) : resolve(message.result);
        return;
      }
      if (message.method === "Page.screencastFrame") {
        const frame = message.params;
        frameWidth = frame.metadata.deviceWidth || frameWidth;
        frameHeight = frame.metadata.deviceHeight || frameHeight;
        screen.src = `data:image/jpeg;base64,${frame.data}`;
        waiting.hidden = true;
        send("Page.screencastFrameAck", { sessionId: frame.sessionId }).catch(() => {});
      } else if (message.method === "Page.frameNavigated") {
        address.value = message.params.frame.url || address.value;
      } else if (message.method === "Page.loadEventFired") {
        updateHistory();
      }
    };
    socket.onerror = () => setStatus("WebSocket error");
    socket.onclose = () => {
      if (socket) closeSocket();
    };
  }

  async function navigate(url) {
    if (!url) return;
    if (!/^https?:\/\//i.test(url)) url = `https://${url}`;
    address.value = url;
    setStatus("Navigating...");
    await send("Page.navigate", { url });
    setStatus("Connected");
    updateHistory();
  }

  async function updateHistory() {
    try {
      const result = await send("Page.getNavigationHistory");
      historyEntries = result.entries;
      historyIndex = result.currentIndex;
    } catch (_) {
      historyEntries = [];
      historyIndex = -1;
    }
  }

  async function historyStep(direction) {
    const index = historyIndex + direction;
    if (!historyEntries[index]) return;
    await send("Page.navigateToHistoryEntry", { entryId: historyEntries[index].id });
    historyIndex = index;
  }

  function pointerPosition(event) {
    const rect = screen.getBoundingClientRect();
    return {
      x: (event.clientX - rect.left) * frameWidth / rect.width,
      y: (event.clientY - rect.top) * frameHeight / rect.height
    };
  }

  async function pointer(event) {
    if (!sessionId || !screen.src) return;
    const point = pointerPosition(event);
    const type = event.type === "pointerdown" ? "mousePressed" :
      event.type === "pointerup" ? "mouseReleased" : "mouseMoved";
    await send("Input.dispatchMouseEvent", {
      type,
      x: point.x,
      y: point.y,
      button: "left",
      clickCount: type === "mousePressed" ? 1 : 0
    });
  }

  $("connect").addEventListener("click", connect);
  $("disconnect").addEventListener("click", closeSocket);
  $("go").addEventListener("click", () => navigate(address.value));
  address.addEventListener("keydown", event => {
    if (event.key === "Enter") navigate(address.value);
  });
  $("back").addEventListener("click", () => historyStep(-1));
  $("forward").addEventListener("click", () => historyStep(1));
  $("reload").addEventListener("click", () => send("Page.reload"));
  screen.addEventListener("pointerdown", event => {
    event.preventDefault();
    pointer(event);
  });
  screen.addEventListener("pointerup", event => {
    event.preventDefault();
    pointer(event);
  });
  screen.addEventListener("pointermove", event => {
    if (event.buttons) pointer(event);
  });
  document.addEventListener("keydown", event => {
    if (!sessionId || event.target === address) return;
    send("Input.dispatchKeyEvent", {
      type: event.type === "keyup" ? "keyUp" : "keyDown",
      key: event.key,
      code: event.code,
      text: event.type === "keydown" && event.key.length === 1 ? event.key : undefined,
      modifiers: (event.altKey ? 1 : 0) | (event.ctrlKey ? 2 : 0) |
        (event.metaKey ? 4 : 0) | (event.shiftKey ? 8 : 0)
    }).catch(() => {});
  });
  $("keyboard").addEventListener("click", () => keyboardInput.focus());
  keyboardInput.addEventListener("input", event => {
    const text = event.target.value;
    event.target.value = "";
    if (text) send("Input.insertText", { text }).catch(() => {});
  });
  window.addEventListener("beforeinstallprompt", event => {
    event.preventDefault();
    deferredPrompt = event;
    $("install").hidden = false;
  });
  $("install").addEventListener("click", async () => {
    if (!deferredPrompt) return;
    deferredPrompt.prompt();
    await deferredPrompt.userChoice;
    deferredPrompt = null;
    $("install").hidden = true;
  });
  window.addEventListener("beforeunload", () => socket?.close());
  if ("serviceWorker" in navigator) {
    navigator.serviceWorker.register("./sw.js");
  }
})();
