/**
 * Lighting panel for the Redragon K708 RGB Pro (EVision).
 *
 * Logitech build of OpenMouse Bridge, not part of upstream OpenMouse. Talks to
 * the active EvisionK708KeyboardClient directly (as upstream's Logitech live
 * zones do), so painting keys is paced by the client's frame limiter instead
 * of the shared busy flag.
 */
import { useState, useSyncExternalStore, type CSSProperties, type ReactNode } from "react";
import * as control from "../../device/controller";
import type { ControlSnapshot } from "../../device/types";
import { displayText, t } from "../../i18n/index";
import { StepperSlider } from "../../shared/ui";
import { EvisionK708KeyboardClient, isEvisionFamily, type K708LightingState } from "./k708-client";
import { K708_GRID_COLUMNS, K708_KEYS, parseHexColor, toHexColor, type Rgb } from "./k708-protocol";

const NO_STATE = (): null => null;
const noSubscribe = (): (() => void) => () => undefined;

function useK708(client: EvisionK708KeyboardClient | null): K708LightingState | null {
  return useSyncExternalStore(
    client ? (listener) => client.subscribe(listener) : noSubscribe,
    client ? () => client.state : NO_STATE,
  );
}

function readableOn([r, g, b]: Rgb): string {
  return 0.299 * r + 0.587 * g + 0.114 * b > 150 ? "#111" : "#f4f4f4";
}

export function K708LightingPanel({ snapshot }: { snapshot: ControlSnapshot }): ReactNode {
  const keyboard = snapshot.keyboard;
  const session = control.keyboardSession();
  const client = session instanceof EvisionK708KeyboardClient ? session : null;
  const state = useK708(client);
  const [solid, setSolid] = useState("#00a0ff");
  const [brush, setBrush] = useState("#ff2060");
  const [error, setError] = useState<string | null>(null);

  if (!keyboard || !isEvisionFamily(keyboard.family)) return null;
  const locale = snapshot.preferences.locale;
  const tab = snapshot.workspaceTab;
  const usbId = `${keyboard.vendorId.toString(16).padStart(4, "0")}:${keyboard.productId.toString(16).padStart(4, "0")}`.toUpperCase();
  const run = (action: (target: EvisionK708KeyboardClient) => Promise<void> | void): void => {
    if (!client) return;
    setError(null);
    try {
      void Promise.resolve(action(client)).catch((reason: unknown) => setError(reason instanceof Error ? reason.message : String(reason)));
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : String(reason));
    }
  };
  const status = error ?? state?.error ?? null;
  const dongle = state?.transport === "dongle";

  return (
    <section className="keyboard-panel" data-workspace-host role="tabpanel" aria-labelledby={`workspace-tab-${tab}`}>
      {status ? <output className="keyboard-status" role="status">{displayText(locale, status)}</output> : null}

      {tab === "overview" ? (
        <article id="keyboard-card" className="setting-card keyboard-workspace-card is-wide">
          <div className="setting-heading">
            <div>
              <h2>{keyboard.name}</h2>
              <small className="setting-note">{displayText(locale, "Per-key RGB lighting only. Untested on hardware: the protocol comes from public references. Nothing is stored on the keyboard.")}</small>
            </div>
          </div>
          <dl className="keyboard-identity">
            <div><dt>{displayText(locale, "Connection")}</dt><dd>{displayText(locale, keyboard.identity.pcbVersion ?? t(locale, "kb.notReported"))}</dd></div>
            <div><dt>{displayText(locale, "USB ID")}</dt><dd>{usbId}</dd></div>
            <div><dt>{displayText(locale, "Frame rate limit")}</dt><dd>{client ? `${Math.floor(1000 / client.frameIntervalMs)}/s` : "—"}</dd></div>
          </dl>
        </article>
      ) : null}

      {tab === "lighting" ? (
        <>
          <article className="setting-card keyboard-workspace-card is-wide">
            <div className="setting-heading">
              <div>
                <h2>{displayText(locale, "Solid colour")}</h2>
                <small className="setting-note">{displayText(locale, dongle
                  ? "Over the 2.4G dongle, updates are held to 10 a second; faster scrambles the colours."
                  : "Sets every key to one colour.")}</small>
              </div>
            </div>
            <div className="keyboard-field-grid">
              <label className="keyboard-field"><span>{displayText(locale, "Colour")}</span>
                <input type="color" value={solid} disabled={!client} onChange={(event) => {
                  const value = event.currentTarget.value;
                  setSolid(value);
                  run((target) => target.setAll(parseHexColor(value)));
                }} />
              </label>
              <button type="button" className="om-btn" disabled={!client} onClick={() => run((target) => target.setAll(parseHexColor(solid)))}>
                {displayText(locale, "Apply to all keys")}
              </button>
            </div>
            <StepperSlider
              id="k708-brightness"
              label={displayText(locale, "Brightness")}
              value={state?.brightness ?? 100}
              min={0}
              max={100}
              step={5}
              scale={["0%", "50%", "100%"]}
              formatValue={(value) => `${Math.round(value)}%`}
              disabled={!client}
              onCommit={(value) => run((target) => target.setBrightness(value))}
            />
          </article>

          <article className="setting-card keyboard-workspace-card is-wide">
            <div className="setting-heading">
              <div>
                <h2>{displayText(locale, "Per-key colours")}</h2>
                <small className="setting-note">{displayText(locale, "Pick a colour, then click keys to paint them.")}</small>
              </div>
              <label className="keyboard-field"><span>{displayText(locale, "Brush")}</span>
                <input type="color" value={brush} disabled={!client} onChange={(event) => setBrush(event.currentTarget.value)} />
              </label>
            </div>
            <div className="keyboard-key-deck">
              <div className="keyboard-matrix" role="group" aria-label={displayText(locale, "Per-key colours")}>
                {[0, 1, 2, 3, 4, 5].map((row) => (
                  <div className="keyboard-matrix-row" key={row} style={{ gridTemplateColumns: `repeat(${K708_GRID_COLUMNS}, minmax(0, 1fr))` }}>
                    {K708_KEYS.filter((key) => key.row === row).map((key) => {
                      const color = state?.colors[key.index] ?? [0, 0, 0];
                      const style: CSSProperties = {
                        gridColumn: `${key.col + 1} / span ${key.span}`,
                        background: state?.live ? toHexColor(color) : undefined,
                        color: state?.live ? readableOn(color) : undefined,
                      };
                      return (
                        <button
                          type="button"
                          key={key.index}
                          className={`keyboard-key${key.label.length > 4 ? " is-long" : ""}`}
                          style={style}
                          disabled={!client}
                          title={displayText(locale, key.label)}
                          aria-label={displayText(locale, key.label)}
                          onClick={() => run((target) => target.setKeys([key.index], parseHexColor(brush)))}
                        >
                          {displayText(locale, key.label)}
                        </button>
                      );
                    })}
                  </div>
                ))}
              </div>
            </div>
          </article>

          <article className="setting-card keyboard-workspace-card is-wide">
            <div className="setting-heading">
              <div>
                <h2>{displayText(locale, "Stop live control")}</h2>
                <small className="setting-note">{displayText(locale, "Stops sending colours. The EVision protocol has no documented command to hand lighting back, and choosing an onboard effect would write the keyboard's stored settings, so none is sent. Use the keyboard's own lighting keys (Fn) or reconnect it to bring back its onboard effect.")}</small>
              </div>
              <button type="button" className="om-btn" disabled={!client || !state?.live} onClick={() => run((target) => target.stopLive())}>
                {displayText(locale, "Stop")}
              </button>
            </div>
          </article>
        </>
      ) : null}
    </section>
  );
}
