import { useEffect, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { isTauri } from "../lib/native";

type Props = {
  variant?: "main" | "video";
  compact?: boolean;
  onMinimize?: () => void;
  onToggleMaximize?: () => void;
  onClose?: () => void;
};

/** Windows 11 Fluent caption buttons (Minimize, Maximize/Restore, Close) for frameless windows. */
export function WindowControls({ variant = "main", compact = false, onMinimize, onToggleMaximize, onClose }: Props) {
  const [maximized, setMaximized] = useState(false);

  useEffect(() => {
    if (variant !== "main" || !isTauri()) return;
    const win = getCurrentWindow();
    let live = true;
    let unlisten: (() => void) | undefined;
    let timer: number | undefined;
    const sync = () => {
      void win
        .isMaximized()
        .then((value) => {
          if (live) setMaximized(value);
        })
        .catch(() => undefined);
    };
    const scheduleSync = () => {
      window.clearTimeout(timer);
      timer = window.setTimeout(sync, 100);
    };
    sync();
    win
      .onResized(scheduleSync)
      .then((off) => {
        if (live) unlisten = off;
        else off();
      })
      .catch(() => undefined);
    return () => {
      live = false;
      window.clearTimeout(timer);
      unlisten?.();
    };
  }, [variant]);

  const stopDrag = (event: React.MouseEvent) => event.stopPropagation();

  const minimize = () => {
    if (onMinimize) return onMinimize();
    if (variant === "main" && isTauri()) void getCurrentWindow().minimize().catch(() => undefined);
  };

  const toggleMaximize = () => {
    if (onToggleMaximize) return onToggleMaximize();
    if (variant === "main" && isTauri()) void getCurrentWindow().toggleMaximize().catch(() => undefined);
  };

  const close = () => {
    if (onClose) return onClose();
    if (variant === "main" && isTauri()) void getCurrentWindow().close().catch(() => undefined);
  };

  return (
    <div className="win-controls no-drag" role="group" aria-label="窗口控制">
      {!compact && (
        <>
          <button type="button" className="win-btn" title="最小化" aria-label="最小化" onMouseDown={stopDrag} onClick={minimize}>
            <svg width="10" height="10" viewBox="0 0 10 10" fill="none" aria-hidden="true">
              <path d="M1 5h8" stroke="currentColor" strokeWidth="1" />
            </svg>
          </button>
          <button
            type="button"
            className="win-btn"
            title={maximized ? "向下还原" : "最大化"}
            aria-label={maximized ? "向下还原" : "最大化"}
            onMouseDown={stopDrag}
            onClick={toggleMaximize}
          >
            {maximized ? (
              <svg width="10" height="10" viewBox="0 0 10 10" fill="none" aria-hidden="true">
                <path d="M3 2.5V1.5h5.5V7H7.5" stroke="currentColor" strokeWidth="1" />
                <rect x="1.5" y="3" width="5.5" height="5.5" stroke="currentColor" strokeWidth="1" />
              </svg>
            ) : (
              <svg width="10" height="10" viewBox="0 0 10 10" fill="none" aria-hidden="true">
                <rect x="1.5" y="1.5" width="7" height="7" stroke="currentColor" strokeWidth="1" />
              </svg>
            )}
          </button>
        </>
      )}
      <button type="button" className="win-btn close" title="关闭" aria-label="关闭" onMouseDown={stopDrag} onClick={close}>
        <svg width="10" height="10" viewBox="0 0 10 10" fill="none" aria-hidden="true">
          <path d="M1.5 1.5l7 7m0-7l-7 7" stroke="currentColor" strokeWidth="1" />
        </svg>
      </button>
    </div>
  );
}
