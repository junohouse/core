import { useEffect, useRef, useState } from "react";
import { X } from "lucide-react";
import { Terminal as Xterm } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import "@xterm/xterm/css/xterm.css";

/** A terminal against a device on this network.
 *
 *  xterm.js does the part that is genuinely hard — ANSI escapes, cursor addressing, scrollback,
 *  selection, resize reflow. Everything here is a pipe, and it stays that way: the moment this
 *  file interprets what a device sent, it has become a second terminal emulator.
 *
 *  **Bytes, not text.** A switch sends telnet negotiation (`0xFF …`) before it sends a prompt,
 *  and nothing guarantees a device's output is UTF-8. The socket is `arraybuffer` and the data
 *  goes through as bytes, so a lossy decode cannot replace them with U+FFFD and leave the
 *  emulator negotiating with rubble.
 *
 *  The socket goes to the **controller**, not to the network monitor that actually dials the
 *  device. That is not indirection for its own sake: the browser WebSocket API cannot set
 *  request headers, so a page has no way to present the agent's bearer token. Core holds it.
 */
export function DeviceTerminal({
  target,
  onClose,
}: {
  /** `address:port`. Port 22 means SSH, and the far side waits for credentials before dialling. */
  target: string;
  onClose: () => void;
}) {
  const container = useRef<HTMLDivElement>(null);
  const socket = useRef<WebSocket | null>(null);
  const ssh = target.endsWith(":22");
  const [asking, setAsking] = useState(ssh);

  useEffect(() => {
    if (!container.current) return;

    const term = new Xterm({
      convertEol: false,
      cursorBlink: true,
      fontFamily: "ui-monospace, SFMono-Regular, Menlo, monospace",
      fontSize: 13,
      theme: { background: "#0f1216", foreground: "#d7dde5" },
    });
    const fit = new FitAddon();
    term.loadAddon(fit);
    term.open(container.current);
    fit.fit();

    // Same origin as everything else this app calls, so it works behind `juno-ui` and behind
    // the dev server without either one knowing the controller's address.
    const scheme = window.location.protocol === "https:" ? "wss" : "ws";
    const ws = new WebSocket(
      `${scheme}://${window.location.host}/terminal?target=${encodeURIComponent(target)}`,
    );
    ws.binaryType = "arraybuffer";
    socket.current = ws;

    ws.onopen = () => term.writeln("\x1b[2mopening…\x1b[0m");
    ws.onmessage = (event) => {
      if (typeof event.data === "string") term.write(event.data);
      else term.write(new Uint8Array(event.data));
    };
    ws.onerror = () => term.writeln("\r\n\x1b[31mthe connection failed\x1b[0m");
    ws.onclose = () => term.writeln("\r\n\x1b[2msession ended\x1b[0m");

    const typed = term.onData((data) => {
      if (ws.readyState === WebSocket.OPEN) ws.send(data);
    });

    // A resize goes up as JSON so the far side can widen the pty. Without it every device wraps
    // at eighty columns whatever the window is showing.
    const resize = () => {
      fit.fit();
      if (ws.readyState === WebSocket.OPEN) {
        ws.send(JSON.stringify({ cols: term.cols, rows: term.rows }));
      }
    };
    window.addEventListener("resize", resize);
    // The panel is `position: fixed` and mounts at zero size, so the `fit` above measured
    // nothing and the terminal came out one column wide — every character of the device's
    // prompt on its own line. A window listener never fires for that, because the window did
    // not change; the element did.
    const watch = new ResizeObserver(resize);
    watch.observe(container.current);
    term.focus();

    return () => {
      watch.disconnect();
      window.removeEventListener("resize", resize);
      typed.dispose();
      ws.close();
      socket.current = null;
      term.dispose();
    };
  }, [target]);

  /** The credentials frame, and the only place in this app that touches a device password.
   *
   *  It goes straight into the socket, is never put in the URL, and is not kept in state after
   *  it is sent — query strings end up in access logs, proxy logs and browser history, and a
   *  password held in a component is one a crash report can carry. */
  function signIn(event: React.FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const form = new FormData(event.currentTarget);
    socket.current?.send(
      JSON.stringify({ user: form.get("user"), password: form.get("password") }),
    );
    event.currentTarget.reset();
    setAsking(false);
  }

  return <div className="device-terminal">
    <div className="device-terminal-bar">
      <span className="mono small">{target}{ssh ? " · SSH" : ""}</span>
      <button onClick={onClose} title="Close this session"><X size={14} /></button>
    </div>
    {asking && <form className="device-terminal-auth" onSubmit={signIn}>
      {/* A real form with a submit button, so a password manager will offer to fill it. Loose
          inputs are how people end up typing a switch password they can remember. */}
      <span className="small dim">This device wants an SSH login.</span>
      <input name="user" placeholder="username" autoComplete="off" required />
      <input name="password" type="password" placeholder="password" required />
      <button className="act" type="submit">Connect</button>
    </form>}
    <div className="device-terminal-screen" ref={container} />
  </div>;
}
