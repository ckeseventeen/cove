import { useEffect, useState } from "react";
import { Ellipsis, HardDriveDownload, LoaderCircle } from "lucide-react";
import type { Route } from "../app/navigation";
import { SOURCE_KINDS } from "../app/sourceKinds";
import type { Library } from "../app/useLibrary";
import { aiLanguageLabel, providerLabel as aiProviderLabel } from "../lib/aiSubtitles";
import { formatBytes, formatRelative, plural } from "../lib/format";
import { providerLabel } from "../lib/media";
import {
  ACCENT_PRESETS,
  applyAppearance,
  loadAccent,
  loadThemeMode,
  saveAccent,
  saveThemeMode,
  subscribeAppearanceStorage,
  systemPrefersDark,
  type AccentPreset,
  type ThemeMode,
} from "../lib/appearance";
import { showContextMenu, setNativeWindowTheme } from "../lib/native";
import {
  clearMetadataCache,
  getAiSubtitleSettings,
  getSyncStatus,
  getUiZoom,
  onSyncState,
  onUiZoom,
  setUiZoom,
  syncNow,
  type Account,
  type AiSubtitleSettings,
  type MediaSource,
  type SyncStatus,
  type UiZoom,
} from "../lib/nimbus";
import { shortcutLabel, SYSTEM } from "../lib/platform";
import { Popup, Segmented } from "../ui/controls";
import { ProviderGlyph } from "../ui/glyphs";
import type { Notify } from "../ui/Toasts";
import { AddStorageSheet } from "./AddStorageSheet";
import { AiSubtitleSettingsSheet } from "./AiSubtitleSettingsSheet";
import { ServiceSettingsSheet } from "./ServiceSettingsSheet";
import { SyncSettingsSheet } from "./SyncSettingsSheet";

type Props = {
  library: Library;
  notify: Notify;
  onNavigate: (route: Route) => void;
  onAddStorage: () => void;
  onRemoveAccount: (account: Account) => void;
  onRemoveSource: (source: MediaSource) => void;
};

function StatusValue({ state, on, off }: { state: boolean | undefined; on: string; off: string }) {
  if (state === undefined) return <span className="row-value">正在检查…</span>;
  return (
    <span className="row-value">
      <span className={`status-dot ${state ? "ok" : "off"}`} />
      {state ? on : off}
    </span>
  );
}

/** System Settings–style grouped form. */
export function SettingsView({ library, notify, onNavigate, onAddStorage, onRemoveAccount, onRemoveSource }: Props) {
  const [pending, setPending] = useState<"clear" | "refresh" | null>(null);
  const [reconnecting, setReconnecting] = useState<Account | null>(null);
  const [configuring, setConfiguring] = useState(false);
  const [aiConfiguring, setAiConfiguring] = useState(false);
  const [aiSettings, setAiSettings] = useState<AiSubtitleSettings | null>(null);
  const [sync, setSync] = useState<SyncStatus | null>(null);
  const [syncSheet, setSyncSheet] = useState(false);
  const [zoom, setZoom] = useState<UiZoom | null>(null);
  const [themeMode, setThemeMode] = useState<ThemeMode>(loadThemeMode);
  const [accent, setAccent] = useState<AccentPreset>(loadAccent);
  const [systemDark, setSystemDark] = useState<boolean>(systemPrefersDark);
  const { status } = library;

  useEffect(() => {
    const query = typeof window.matchMedia === "function" ? window.matchMedia("(prefers-color-scheme: dark)") : null;
    if (query) {
      const update = (event: MediaQueryListEvent) => setSystemDark(event.matches);
      setSystemDark(query.matches);
      query.addEventListener("change", update);
      const offStorage = subscribeAppearanceStorage((nextMode, nextAccent) => {
        setThemeMode(nextMode);
        setAccent(nextAccent);
      });
      return () => {
        query.removeEventListener("change", update);
        offStorage();
      };
    }
    return subscribeAppearanceStorage((nextMode, nextAccent) => {
      setThemeMode(nextMode);
      setAccent(nextAccent);
    });
  }, []);

  const changeThemeMode = (next: ThemeMode) => {
    setThemeMode(next);
    saveThemeMode(next);
    applyAppearance(next, loadAccent());
    setNativeWindowTheme(next);
  };

  const changeAccent = (next: AccentPreset) => {
    setAccent(next);
    saveAccent(next);
    applyAppearance(loadThemeMode(), next);
  };

  useEffect(() => {
    let live = true;
    void getUiZoom()
      .then((value) => live && setZoom(value))
      .catch(() => undefined);
    const off = onUiZoom((level) => setZoom((value) => value && { ...value, level }));
    return () => {
      live = false;
      off();
    };
  }, []);

  useEffect(() => {
    let live = true;
    void getAiSubtitleSettings()
      .then((value) => live && setAiSettings(value))
      .catch(() => undefined);
    return () => {
      live = false;
    };
  }, []);

  // Follow sync rounds, whether started here or by the timer.
  useEffect(() => {
    let live = true;
    const load = () =>
      void getSyncStatus()
        .then((value) => live && setSync(value))
        .catch(() => undefined);
    load();
    const off = onSyncState((phase) => {
      if (phase === "started") setSync((value) => value && { ...value, running: true });
      else load();
    });
    return () => {
      live = false;
      off();
    };
  }, []);

  const syncAgain = () => {
    setSync((value) => value && { ...value, running: true });
    void syncNow()
      .then((value) => {
        setSync(value);
        notify("同步完成", "success");
      })
      .catch((cause) => {
        void getSyncStatus().then(setSync).catch(() => undefined);
        notify(`同步失败：${cause instanceof Error ? cause.message : String(cause)}`, "error");
      });
  };
  const syncAccount = sync?.accountId ? library.accounts.find((account) => account.id === sync.accountId) : undefined;

  const changeZoom = (value: string) => {
    void setUiZoom(Number(value))
      .then(setZoom)
      .catch((cause) => notify(cause instanceof Error ? cause.message : String(cause), "error"));
  };

  const run = async (action: "clear" | "refresh") => {
    if (pending) return;
    setPending(action);
    try {
      if (action === "clear") {
        await clearMetadataCache();
        library.clearMovieMetadata();
        notify("已清除资料缓存。再次浏览时会重新匹配海报与简介。", "success");
      } else {
        await library.refresh();
        notify("状态已刷新", "success");
      }
    } catch (cause) {
      notify(cause instanceof Error ? cause.message : String(cause), "error");
    } finally {
      setPending(null);
    }
  };

  return (
    <div className="page narrow">
      <header className="page-header">
        <div className="heading">
          <h1 className="large-title">设置</h1>
        </div>
      </header>

      <section className="group">
        <h2 className="group-title">存储位置</h2>
        <div className="group-box">
          {library.accounts.map((account) => (
            <div className="group-row" key={account.id}>
              <ProviderGlyph provider={account.provider} />
              <span className="row-main">
                <span className="row-title">{account.label}</span>
                <span className="row-subtitle">{account.provider === "local" ? SYSTEM.thisComputer : providerLabel(account.provider)}</span>
              </span>
              <button
                className="icon-btn"
                title="更多"
                aria-label={`${account.label} 的更多操作`}
                onClick={(event) =>
                  void showContextMenu(event, [
                    { label: "打开", action: () => onNavigate({ name: "storage", accountId: account.id, path: "/" }) },
                    ...(account.provider !== "local"
                      ? ([
                          { label: "重新连接…", action: () => setReconnecting(account) },
                          "separator",
                          { label: "移除…", destructive: true, action: () => onRemoveAccount(account) },
                        ] as const)
                      : []),
                  ])
                }
              >
                <Ellipsis size={15} />
              </button>
            </div>
          ))}
        </div>
        <p className="group-footer">
          密码与授权令牌只保存在 {SYSTEM.systemKeychain}中，失效时可在“更多”菜单中选择“重新连接…”。移除账号不会改动存储中的文件。{" "}
          <button className="btn plain inline" onClick={onAddStorage}>
            添加存储…
          </button>
        </p>
      </section>

      <section className="group">
        <h2 className="group-title">媒体文件夹</h2>
        <div className="group-box">
          {library.sources.map((source) => {
            const scanning = library.scanningIds.has(source.id);
            const provider = library.accounts.find((account) => account.id === source.accountId)?.provider ?? "";
            const progress = library.scanProgress.get(source.id);
            const progressLabel = progress?.discoveredFiles
              ? `正在扫描（已发现 ${progress.discoveredFiles} 项）`
              : "正在扫描";
            return (
              <div className="group-row" key={source.id}>
                <span className={`glyph ${SOURCE_KINDS[source.kind].glyph}`}>
                  {(() => {
                    const Icon = SOURCE_KINDS[source.kind].icon;
                    return <Icon size={15} />;
                  })()}
                </span>
                <span className="row-main">
                  <span className="row-title">{source.label}</span>
                  <span className="row-subtitle" title={source.remoteRoot}>
                    {providerLabel(provider)} · {source.remoteRoot}
                  </span>
                </span>
                <span className="row-value">
                  {scanning ? <LoaderCircle className="spin" size={12} /> : null}
                  {scanning ? progressLabel : `扫描于 ${formatRelative(source.lastScanAt)}`}
                </span>
                {scanning && (
                  <button className="btn" onClick={() => void library.cancelScan(source)}>
                    取消
                  </button>
                )}
                <button
                  className="icon-btn"
                  title="更多"
                  aria-label={`${source.label} 的更多操作`}
                  onClick={(event) =>
                    void showContextMenu(event, [
                      scanning
                        ? { label: "取消扫描", action: () => void library.cancelScan(source) }
                        : { label: "重新扫描", action: () => void library.scanSource(source) },
                      { label: "在文件中显示", action: () => onNavigate({ name: "storage", accountId: source.accountId, path: source.remoteRoot }) },
                      "separator",
                      { label: "移除…", destructive: true, action: () => onRemoveSource(source) },
                    ])
                  }
                >
                  <Ellipsis size={15} />
                </button>
              </div>
            );
          })}
          {!library.sources.length && (
            <div className="group-row">
              <span className="row-main row-subtitle">还没有媒体文件夹。在“位置”中打开文件夹，选择“添加到资料库”。</span>
            </div>
          )}
        </div>
        <p className="group-footer">
          只扫描这里列出的文件夹及其子文件夹，共索引 {plural(library.files.length, "个媒体文件")}，不会下载云端原文件。
        </p>
      </section>

      {library.offline.size > 0 && (
        <section className="group">
          <h2 className="group-title">离线视频</h2>
          <div className="group-box">
            {[...library.offline.values()]
              .filter((item) => item.state !== "cancelled")
              .map((item) => {
                const file = library.filesById.get(item.fileId);
                const active = item.state === "queued" || item.state === "downloading";
                return (
                  <div className="group-row" key={item.fileId}>
                    <span className="glyph blue">
                      <HardDriveDownload size={15} />
                    </span>
                    <span className="row-main">
                      <span className="row-title truncate" title={file?.displayName}>
                        {file?.displayName ?? "已不在资料库中的视频"}
                      </span>
                      <span className={`row-subtitle ${item.state === "failed" ? "error" : ""}`}>
                        {item.state === "done"
                          ? formatBytes(item.total)
                          : item.state === "queued"
                            ? "等待下载"
                            : item.state === "downloading"
                              ? `正在下载 ${formatBytes(item.received)} / ${formatBytes(item.total)}`
                              : (item.message ?? "下载失败")}
                      </span>
                    </span>
                    <button
                      className="icon-btn"
                      title="更多"
                      aria-label="下载的更多操作"
                      onClick={(event) =>
                        void showContextMenu(event, [
                          ...(item.state === "failed" ? [{ label: "重新下载", action: () => void library.download([item.fileId]) }] : []),
                          active
                            ? { label: "取消下载", action: () => library.cancelDownload([item.fileId]) }
                            : { label: "移除下载", destructive: true, action: () => library.removeDownload([item.fileId]) },
                        ])
                      }
                    >
                      <Ellipsis size={15} />
                    </button>
                  </div>
                );
              })}
          </div>
          <p className="group-footer">
            已下载 {formatBytes([...library.offline.values()].filter((item) => item.state === "done").reduce((sum, item) => sum + item.total, 0))}
            。下载的视频播放时不再走网络；在影视详情的“⋯”或剧集的右键菜单中下载。
          </p>
        </section>
      )}

      <section className="group">
        <h2 className="group-title">多端同步</h2>
        <div className="group-box">
          <div className="group-row">
            <span className="row-main">
              <span className="row-title">
                {!sync?.accountId
                  ? "未开启"
                  : syncAccount?.provider === "local"
                    ? sync.folder
                    : `${syncAccount?.label ?? "已移除的存储"} · ${sync.folder}`}
              </span>
              <span className={`row-subtitle ${sync?.lastError ? "error" : ""}`}>
                {!sync?.accountId
                  ? "在几台电脑间同步媒体文件夹、播放和阅读进度、播放列表"
                  : sync.running
                    ? "正在同步…"
                    : sync.lastError
                      ? `同步失败：${sync.lastError}`
                      : `“${sync.deviceName}”上次同步于 ${formatRelative(sync.lastSyncAt)}`}
              </span>
            </span>
            {sync?.accountId && (
              <button className="btn" disabled={sync.running} onClick={syncAgain}>
                {sync.running && <LoaderCircle className="spin" size={12} />}
                立即同步
              </button>
            )}
            <button className="btn" disabled={!sync} onClick={() => setSyncSheet(true)}>
              设置…
            </button>
          </div>
          {sync?.accountId &&
            sync.devices.map((device) => (
              <div className="group-row" key={device.id ?? `${device.name}:${device.syncedAt}`}>
                <span className="row-main">
                  <span className="row-title">{device.name}</span>
                </span>
                <span className="row-value">同步于 {formatRelative(device.syncedAt)}</span>
              </div>
            ))}
        </div>
        <p className="group-footer">
          每台电脑选同一个网盘和文件夹即可，每隔几分钟自动同步。本机磁盘上的文件夹不参与同步，密码和授权也不会离开这台电脑。
        </p>
      </section>

      <section className="group">
        <h2 className="group-title">外观</h2>
        <div className="group-box">
          <div className="group-row">
            <span className="row-main">
              <span className="row-title">外观模式</span>
              <span className="row-subtitle">
                {themeMode === "system"
                  ? `跟随系统（当前为${systemDark ? "深色" : "浅色"}）`
                  : themeMode === "dark"
                    ? "始终使用深色影院模式"
                    : "始终使用浅色通透模式"}
              </span>
            </span>
            <Segmented<ThemeMode>
              ariaLabel="外观模式"
              value={themeMode}
              onChange={changeThemeMode}
              options={[
                { value: "system", label: "跟随系统" },
                { value: "light", label: "浅色" },
                { value: "dark", label: "深色" },
              ]}
            />
          </div>
          <div className="group-row">
            <span className="row-main">
              <span className="row-title">主题强调色</span>
              <span className="row-subtitle">应用于按钮、进度条、选中态与视频控制栏</span>
            </span>
            <div className="accent-swatches" role="radiogroup" aria-label="主题强调色">
              {ACCENT_PRESETS.map((preset) => (
                <button
                  key={preset.id}
                  type="button"
                  role="radio"
                  aria-checked={accent === preset.id}
                  className={`accent-swatch ${accent === preset.id ? "active" : ""}`}
                  onClick={() => changeAccent(preset.id)}
                >
                  <span
                    className="accent-swatch-dot"
                    style={{
                      background:
                        themeMode === "dark" || (themeMode === "system" && systemDark)
                          ? preset.swatchDark
                          : preset.swatchLight,
                    }}
                    aria-hidden="true"
                  />
                  <span>{preset.label}</span>
                </button>
              ))}
            </div>
          </div>
        </div>
      </section>

      <section className="group">
        <h2 className="group-title">显示</h2>
        <div className="group-box">
          <div className="group-row">
            <span className="row-main">
              <span className="row-title">界面大小</span>
              <span className="row-subtitle">文字、图标与间距一同缩放，主窗口和视频控制栏都适用</span>
            </span>
            {zoom && (
              <Popup
                ariaLabel="界面大小"
                value={String(zoom.level)}
                options={zoom.levels.map((level) => ({
                  value: String(level),
                  label: `${Math.round(level * 100)}%${level === 1 ? "（默认）" : ""}`,
                }))}
                onChange={changeZoom}
              />
            )}
          </div>
        </div>
        <p className="group-footer">{shortcutLabel(`也可以在“${SYSTEM.viewMenu}”菜单中调整：⌘= 放大，⌘− 缩小，⌘0 恢复实际大小。`)}</p>
      </section>

      <section className="group">
        <h2 className="group-title">服务</h2>
        <div className="group-box">
          <div className="group-row">
            <span className="row-main">
              <span className="row-title">智能字幕</span>
              <span className="row-subtitle">
                {aiSettings
                  ? `默认：${aiProviderLabel(aiSettings.provider)} · 源语言 ${aiLanguageLabel(aiSettings.language)}`
                  : "统一管理语音转写服务、API 密钥与默认字幕偏好"}
              </span>
            </span>
            <StatusValue
              state={
                aiSettings
                  ? aiSettings.provider === "custom"
                    ? !!aiSettings.customBaseUrl.trim()
                    : !!aiSettings.savedKeys[aiSettings.provider]
                  : undefined
              }
              on="已配置"
              off="未配置"
            />
            <button className="btn" onClick={() => setAiConfiguring(true)}>
              设置…
            </button>
          </div>
          <div className="group-row">
            <span className="row-main">
              <span className="row-title">百度网盘授权</span>
              <span className="row-subtitle">登录百度网盘所需的开放平台应用配置</span>
            </span>
            <StatusValue state={status?.baiduConfigured} on="已配置" off="未配置" />
            <button className="btn" onClick={() => setConfiguring(true)}>
              设置…
            </button>
          </div>
          <div className="group-row">
            <span className="row-main">
              <span className="row-title">TMDB 影视资料</span>
              <span className="row-subtitle">海报、简介与中文片名</span>
            </span>
            <StatusValue state={status?.tmdbConfigured} on="已配置" off="未配置" />
            <button className="btn" onClick={() => setConfiguring(true)}>
              设置…
            </button>
          </div>
          <div className="group-row">
            <span className="row-main">
              <span className="row-title">播放内核</span>
              <span className="row-subtitle">libmpv 硬件解码，支持多音轨与字幕</span>
            </span>
            <StatusValue state={status?.mpvAvailable} on="可用" off="不可用" />
          </div>
          <div className="group-row">
            <span className="row-main">
              <span className="row-title">本地数据库</span>
              <span className="row-subtitle">{status?.platform ?? SYSTEM.system}</span>
            </span>
            <StatusValue state={status?.databaseReady} on="正常" off="初始化中" />
          </div>
        </div>
        <p className="group-footer">云端播放通过只监听 127.0.0.1 的本机代理进行，播放链接使用短期令牌。</p>
      </section>

      <section className="group">
        <h2 className="group-title">维护</h2>
        <div className="group-box">
          <div className="group-row">
            <span className="row-main">
              <span className="row-title">资料缓存</span>
              <span className="row-subtitle">清除后，海报、简介与歌词会在下次浏览时重新获取</span>
            </span>
            <button className="btn" disabled={pending !== null} onClick={() => void run("clear")}>
              {pending === "clear" && <LoaderCircle className="spin" size={12} />}
              清除缓存
            </button>
          </div>
          <div className="group-row">
            <span className="row-main">
              <span className="row-title">连接与索引状态</span>
              <span className="row-subtitle">重新读取账号、媒体文件夹与服务配置</span>
            </span>
            <button className="btn" disabled={pending !== null} onClick={() => void run("refresh")}>
              {pending === "refresh" && <LoaderCircle className="spin" size={12} />}
              刷新
            </button>
          </div>
        </div>
      </section>

      {syncSheet && sync && (
        <SyncSettingsSheet
          status={sync}
          accounts={library.accounts}
          onClose={() => setSyncSheet(false)}
          onSaved={(value) => {
            setSync(value);
            notify(value.accountId ? "已开启多端同步，正在同步…" : "已关闭多端同步", "success");
          }}
        />
      )}

      {configuring && (
        <ServiceSettingsSheet
          onClose={() => setConfiguring(false)}
          onSaved={() => {
            notify("服务配置已保存", "success");
            void library.refresh().catch(() => undefined);
          }}
        />
      )}

      {aiConfiguring && (
        <AiSubtitleSettingsSheet
          onClose={() => setAiConfiguring(false)}
          onSaved={(settings) => {
            setAiSettings(settings);
            notify("智能字幕设置已保存", "success");
          }}
        />
      )}

      {reconnecting && (
        <AddStorageSheet
          account={reconnecting}
          onClose={() => setReconnecting(null)}
          onAdded={(account) => {
            notify(`已重新连接“${account.label}”`, "success");
            void library.refresh().catch(() => undefined);
          }}
        />
      )}
    </div>
  );
}
