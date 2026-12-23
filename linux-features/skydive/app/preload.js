// Skydive on Linux, preload side: the page's one way to the main process.
// Appended to the app's preload script, which is sandboxed and cannot load
// files of its own.
(() => {
  const { contextBridge, ipcRenderer } = require("electron");
  const CHANNEL = "codex-linux-skydive";
  contextBridge.exposeInMainWorld("codexLinuxSkydive", {
    request: (message) => ipcRenderer.invoke(CHANNEL, message),
    onEvent: (listener) => {
      ipcRenderer.on(CHANNEL, (_event, message) => listener(message));
    },
  });
})();
