import { useEffect, useState } from "react";
import { Check, CircleAlert, ExternalLink, LoaderCircle, Sparkles, Trash2 } from "lucide-react";
import {
  getAiSubtitleSettings,
  openExternalUrl,
  saveAiSubtitleSettings,
  type AiSubtitleConfig,
  type MediaFile,
  type SubtitleProgress,
  type SubtitleResult,
} from "../lib/nimbus";
import { AI_LANGUAGES, AI_PROVIDERS, aiEndpoint, savedKeyOwner, type AiProvider } from "../lib/aiSubtitles";
import { SYSTEM } from "../lib/platform";
import { Popup, Segmented } from "../ui/controls";
import { Sheet } from "../ui/Sheet";

type Mode = AiSubtitleConfig["mode"];
type Scope = AiSubtitleConfig["scope"];

export function AiSubtitlesSheet({
  file,
  cached,
  activeProgress,
  jobError,
  jobResult,
  onClose,
  onStart,
  onCancel,
  onDelete,
}: {
  file: MediaFile;
  cached: boolean;
  activeProgress: SubtitleProgress | null;
  jobError: string | null;
  jobResult: SubtitleResult | null;
  onClose: () => void;
  onStart: (fileId: string, config: AiSubtitleConfig) => Promise<void>;
  onCancel: (fileId: string) => Promise<void>;
  onDelete: (fileId: string) => Promise<void>;
}) {
  const [provider, setProvider] = useState<AiProvider>("siliconflow");
  const [keys, setKeys] = useState<Partial<Record<AiProvider, string>>>({});
  const [savedKeys, setSavedKeys] = useState<Record<string, boolean>>({});
  const [baseUrl, setBaseUrl] = useState("");
  const [model, setModel] = useState("");
  const [mode, setMode] = useState<Mode>("translate_zh");
  const [scope, setScope] = useState<Scope>("full");
  const [language, setLanguage] = useState("auto");
  const [autoGenerate, setAutoGenerate] = useState(true);
  const [cancelling, setCancelling] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const [localError, setLocalError] = useState<string | null>(null);
  const [deletedNotice, setDeletedNotice] = useState(false);

  useEffect(() => {
    let disposed = false;
    const load = async () => {
      // One-time migration of legacy plaintext key in localStorage into Keychain.
      let legacy: string | null = null;
      let owner: AiProvider | null = null;
      try {
        legacy = localStorage.getItem("cove_ai_key");
        if (legacy) {
          owner = savedKeyOwner(localStorage.getItem("cove_ai_key_provider"), localStorage.getItem("cove_ai_provider")) ?? "siliconflow";
          await saveAiSubtitleSettings({ apiKeys: { [owner]: legacy } });
          localStorage.removeItem("cove_ai_key");
        }
      } catch {
        // Best-effort migration.
      }
      const settings = await getAiSubtitleSettings();
      if (disposed) return;
      setProvider(settings.provider);
      setMode(settings.mode);
      setScope(settings.scope);
      setLanguage(settings.language || "auto");
      setAutoGenerate(settings.autoGenerate ?? true);
      setBaseUrl(settings.customBaseUrl);
      setModel(settings.customModel);
      setSavedKeys(settings.savedKeys);
    };
    void load().catch(() => undefined);
    return () => {
      disposed = true;
    };
  }, []);

  const busy = !!activeProgress;
  const selected = AI_PROVIDERS.find((item) => item.value === provider) ?? AI_PROVIDERS[0];
  const apiKey = keys[provider] ?? "";
  const setApiKey = (value: string) => setKeys((current) => ({ ...current, [provider]: value }));
  const hasSavedKey = !!savedKeys[provider];
  const canGenerate = !busy && !deleting && (Boolean(apiKey.trim()) || hasSavedKey || provider === "custom");

  const generate = async () => {
    setLocalError(null);
    setDeletedNotice(false);
    const trimmedKey = apiKey.trim();
    try {
      const updated = await saveAiSubtitleSettings({
        provider,
        mode,
        scope,
        language,
        autoGenerate,
        ...(provider === "custom" ? { customBaseUrl: baseUrl.trim(), customModel: model.trim() } : {}),
        ...(trimmedKey ? { apiKeys: { [provider]: trimmedKey } } : {}),
      });
      setSavedKeys(updated.savedKeys);
      if (trimmedKey) setApiKey("");
    } catch {
      // Saving defaults/key may fail outside Tauri preview; still attempt generation or surface backend error.
    }
    void onStart(file.id, {
      provider,
      apiKey: trimmedKey,
      baseUrl: aiEndpoint(provider, baseUrl),
      model: provider === "custom" ? model.trim() || undefined : selected.model,
      mode,
      scope,
      language,
    }).catch(() => undefined);
    onClose();
  };

  const handleCancel = async () => {
    setCancelling(true);
    setLocalError(null);
    try {
      await onCancel(file.id);
    } catch (cause) {
      setLocalError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setCancelling(false);
    }
  };

  const handleDelete = async () => {
    setDeleting(true);
    setLocalError(null);
    try {
      await onDelete(file.id);
      setDeletedNotice(true);
    } catch (cause) {
      setLocalError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setDeleting(false);
    }
  };

  const shownError = localError || jobError;

  return (
    <Sheet onClose={onClose} labelledBy="ai-subtitles-title" width={480} centered dismissOnBackdrop={true}>
      <div className="sheet-header">
        <span className="glyph purple">
          <Sparkles size={16} />
        </span>
        <div>
          <h2 className="sheet-title" id="ai-subtitles-title">
            生成 AI 字幕
          </h2>
          <p className="sheet-subtitle">{cached ? "这个视频已有生成的字幕，可以重新生成或清除缓存。" : "按当前播放进度边播边生成并实时加载，无需等待整部完成。"}</p>
        </div>
      </div>
      <div className="sheet-body">
        <div className="form-grid">
          <label>服务</label>
          <div className="form-inline">
            <Popup<AiProvider>
              ariaLabel="AI 服务"
              value={provider}
              onChange={setProvider}
              options={AI_PROVIDERS.map((item) => ({ value: item.value, label: item.label }))}
            />
            <span className="secondary form-hint">{selected.hint}</span>
          </div>
          <label className="top" htmlFor="ai-key">API 密钥</label>
          <div>
            <input
              id="ai-key"
              className="field"
              type="password"
              value={apiKey}
              placeholder={hasSavedKey ? `已在${SYSTEM.keychain}中保存（留空则沿用，输入可更新）` : selected.placeholder}
              autoComplete="off"
              data-autofocus={!hasSavedKey ? true : undefined}
              onChange={(event) => setApiKey(event.target.value)}
            />
            {selected.keyUrl && (
              <button type="button" className="form-link" onClick={() => void openExternalUrl(selected.keyUrl!)}>
                获取 {selected.label} 密钥 <ExternalLink size={11} />
              </button>
            )}
          </div>
          {provider === "custom" && (
            <>
              <label htmlFor="ai-url">接口地址</label>
              <input
                id="ai-url"
                className="field"
                value={baseUrl}
                placeholder="http://127.0.0.1:8000/v1/audio/transcriptions"
                onChange={(event) => setBaseUrl(event.target.value)}
              />
              <label htmlFor="ai-model">模型</label>
              <input id="ai-model" className="field" value={model} placeholder="whisper-large-v3" onChange={(event) => setModel(event.target.value)} />
            </>
          )}
          <label>源语言</label>
          <Popup<string>
            ariaLabel="视频源语言"
            value={language}
            onChange={setLanguage}
            options={AI_LANGUAGES.map((item) => ({ value: item.value, label: item.label }))}
          />
          <label>字幕语言</label>
          <Segmented<Mode>
            ariaLabel="字幕语言"
            value={mode}
            onChange={setMode}
            options={[
              { value: "translate_zh", label: "中文" },
              { value: "bilingual", label: "双语" },
              { value: "original", label: "原文" },
            ]}
          />
          <label>范围</label>
          <Segmented<Scope>
            ariaLabel="生成范围"
            value={scope}
            onChange={setScope}
            options={[
              { value: "full", label: "边播边生成（整部）" },
              { value: "preview", label: "仅前 5 分钟" },
            ]}
          />
          <label>无感自动生成</label>
          <Segmented<"on" | "off">
            ariaLabel="播放无字幕视频时自动生成"
            value={autoGenerate ? "on" : "off"}
            onChange={(v) => setAutoGenerate(v === "on")}
            options={[
              { value: "on", label: "开启" },
              { value: "off", label: "关闭" },
            ]}
          />
        </div>
        <p className="form-note">密钥保存在 {SYSTEM.systemKeychain}中，可在“设置 › 服务 › 智能字幕”统一管理。生成时会把音轨发送到所选服务，可能产生费用。</p>
        {activeProgress && (
          <div className="ai-progress">
            <div className="progress">
              <span style={{ width: `${Math.max(3, Math.min(100, activeProgress.percent))}%` }} />
            </div>
            <p className="secondary">
              <LoaderCircle className="spin" size={12} /> {activeProgress.message}（{activeProgress.percent}%）
            </p>
          </div>
        )}
        {!activeProgress && jobResult && !deletedNotice && (
          <p className="form-success">
            <Check size={14} /> 已生成 {jobResult.segmentCount} 条字幕{jobResult.applied ? "并加载到当前视频" : "，下次打开该视频时会自动加载"}。
          </p>
        )}
        {deletedNotice && !activeProgress && (
          <p className="form-note">已删除此视频的缓存 AI 字幕。</p>
        )}
        {shownError && (
          <p className="form-error">
            <CircleAlert size={14} /> {shownError}
          </p>
        )}
      </div>
      <div className="sheet-footer">
        {busy ? (
          <>
            <button type="button" className="btn" onClick={onClose}>
              后台运行
            </button>
            <button type="button" className="btn prominent" disabled={cancelling} onClick={() => void handleCancel()}>
              {cancelling && <LoaderCircle className="spin" size={12} />}
              取消生成
            </button>
          </>
        ) : (
          <>
            {cached && (
              <button type="button" className="btn" disabled={deleting} onClick={() => void handleDelete()}>
                {deleting ? <LoaderCircle className="spin" size={12} /> : <Trash2 size={13} />}
                删除缓存
              </button>
            )}
            <div className="spacer" />
            <button type="button" className="btn" onClick={onClose}>
              {jobResult ? "完成" : "取消"}
            </button>
            <button type="button" className="btn prominent" disabled={!canGenerate} onClick={() => void generate()}>
              <Sparkles size={13} />
              {cached ? "重新生成" : "生成"}
            </button>
          </>
        )}
      </div>
    </Sheet>
  );
}
