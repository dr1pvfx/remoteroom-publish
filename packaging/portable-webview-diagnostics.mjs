// Inspect the isolated CI WebView2 page. Never print IPC data or credential fields.
const port = Number(process.argv[2]);
if (!(port > 0 && port < 65536)) throw new Error("Missing local diagnostic port");
const endpoint = new URL(`http://127.0.0.1:${port}/json/list`);
const targets = await (await fetch(endpoint, {signal: AbortSignal.timeout(2500)})).json();
for (const target of targets.filter(t => t.type === "page" || t.type === "webview")) {
  const url = new URL(target.webSocketDebuggerUrl);
  if (url.hostname !== "127.0.0.1" || Number(url.port) !== port) continue;
  const socket = new WebSocket(url);
  const response = await new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error("WebView2 diagnostic timeout")), 3000);
    socket.addEventListener("error", () => {clearTimeout(timer); reject(new Error("WebView2 endpoint unavailable"));});
    socket.addEventListener("open", () => socket.send(JSON.stringify({
      id: 1, method: "Runtime.evaluate", params: {returnByValue: true, expression: `(() => {
        const video = document.querySelector("video");
        return {urlScheme: location.protocol, documentState: document.readyState,
          title: document.title, scriptCount: document.scripts.length,
          ipc: typeof window.ipc?.postMessage, desktopControl: typeof window.desktopControl,
          status: document.getElementById("status")?.textContent?.slice(0,200),
          videoState: video?.readyState, videoError: video?.error?.message,
          h264: video?.canPlayType('video/mp4; codecs="avc1.42E01E"')};
      })()`},
    })));
    socket.addEventListener("message", evt => {
      const message = JSON.parse(evt.data);
      if (message.id !== 1) return;
      clearTimeout(timer);
      resolve(message.result?.result?.value ?? message.error);
    });
  });
  console.log("WebView2 diagnostic:", JSON.stringify(response));
  socket.close();
}
