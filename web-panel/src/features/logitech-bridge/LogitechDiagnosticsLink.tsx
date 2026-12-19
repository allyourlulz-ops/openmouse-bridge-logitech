/**
 * The Logitech empty state's way out: while Bridge's native Logitech driver
 * is on but lists no Logitech mouse, a link to Bridge's read-only diagnostics
 * (every Logitech HID interface the OS reports, what Bridge made of each,
 * whether the panel holds it, and the last detection error). Renders nothing
 * otherwise. Logitech build only (see LOCAL-CHANGES.md).
 */
import { useEffect, useState, type ReactNode } from "react";
import { listLogitechDevices, logitechDiagnosticsUrl } from "./logitech-bridge";

const POLL_MS = 5_000;
/** English only, like the rest of the Logitech build's additions. */
const LABEL = "Logitech mouse not showing? Open Bridge's Logitech diagnostics";

export function LogitechDiagnosticsLink(): ReactNode {
  const [show, setShow] = useState(false);
  useEffect(() => {
    let alive = true;
    const check = () => {
      listLogitechDevices()
        .then((list) => {
          if (alive) setShow(list.enabled && !list.devices.some((device) => device.pointer));
        })
        .catch(() => {
          if (alive) setShow(false);
        });
    };
    check();
    const id = window.setInterval(check, POLL_MS);
    return () => {
      alive = false;
      window.clearInterval(id);
    };
  }, []);
  if (!show) return null;
  return (
    <a
      className="om-device-block-meta om-logitech-diagnostics"
      href={logitechDiagnosticsUrl()}
      target="_blank"
      rel="noreferrer"
    >
      {LABEL}
    </a>
  );
}
