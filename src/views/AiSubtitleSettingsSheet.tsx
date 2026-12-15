import { useEffect, useState, type FormEvent } from "react";
import { CircleAlert, ExternalLink, LoaderCircle, Sparkles, Trash2 } from "lucide-react";
import { AI_LANGUAGES, AI_PROVIDERS, type AiProvider } from "../lib/aiSubtitles";
import {
  getAiSubtitleSettings,
  openExternalUrl,
  saveAiSubtitleSettings,
  type AiSubtitleConfig,
  type AiSubtitleSettings,
  type AiSubtitleSettingsPatch,
} from "../lib/nimbus";
import { SYSTEM } from "../lib/platform";
import { Popup, Segmented } from "../ui/controls";
import { Sheet } from "../ui/Sheet";

type Mode = AiSubtitleConfig["mode"];
type Scope = AiSubtitleConfig["scope"];

type Props = {
  onClose: () => void;
  onSaved: (settings: AiSubtitleSettings) => void;
};

/** Unified Smart Subtitles defaults and per-provider Keychain management inside Settings. */
export function AiSubtitleSettingsSheet({ onClose, onSaved }: Props) {
  const [loaded, setLoaded] = useState<AiSubtitleSettings | null>(null);
  const [provider, setProvider] = useState<AiProvider>("siliconflow");
  const [mode, setMode] = useState<Mode>("translate_zh");
  const [scope, setScope] = useState<Scope>("full");
  const [language, setLanguage] = useState("auto");
  const [autoGenerate, setAutoGenerate] = useState(true);
  const [customBaseUrl, setCustomBaseUrl] = useState("");
  const [customModel, setCustomModel] = useState("");
  const [keyInputs, setKeyInputs] = useState<Partial<Record<AiProvider, string>>>({});
  const [clearedKeys, setClearedKeys] = useState<Partial<Record<AiProvider, boolean>>>({});
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");

  useEffect(() => {
    let live = true;
    void getAiSubtitleSettings()
      .then((settings) => {
        if (!live) return;
        setLoaded(settings);
        setProvider(settings.provider);
        setMode(settings.mode);
        setScope(settings.scope);
        setLanguage(settings.language || "auto");
        setAutoGenerate(settings.autoGenerate ?? true);
        setCustomBaseUrl(settings.customBaseUrl);
        setCustomModel(settings.customModel);
      })
      .catch((cause) => {
        if (live) setError(cause instanceof Error ? cause.message : String(cause));
      });
    return () => {
      live = false;
    };
  }, []);

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    if (!loaded || saving) return;
    const apiKeys: Record<string, string> = {};
    for (const item of AI_PROVIDERS) {
      const draft = keyInputs[item.value]?.trim() ?? "";
      if (draft) {
        apiKeys[item.value] = draft;
      } else if (clearedKeys[item.value]) {
        apiKeys[item.value] = "";
      }
    }
    const patch: AiSubtitleSettingsPatch = {
      provider,
      mode,
      scope,
      language,
      autoGenerate,
      customBaseUrl: customBaseUrl.trim(),
      customModel: customModel.trim(),
      ...(Object.keys(apiKeys).length > 0 ? { apiKeys } : {}),
    };
    setSaving(true);
    setError("");
    try {
      const updated = await saveAiSubtitleSettings(patch);
      onSaved(updated);
      onClose();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSaving(false);
    }
  };

  return (
    <Sheet onClose={onClose} labelledBy="ai-subtitle-settings-title" width={540} dismissOnBackdrop={false}>
      <form onSubmit={submit}>
        <div className="sheet-header">
          <span className="glyph purple">
            <Sparkles size={16} />
          </span>
          <div>
            <h2 className="sheet-title" id="ai-subtitle-settings-title">
              智能字幕设置
            </h2>
            <p className="sheet-subtitle">统一管理识别服务、各平台 API 密钥与边播边生成偏好。</p>
          </div>
        </div>
        <div className="sheet-body">
          <div className="form-grid">
            <label className="top">默认服务</label>
            <div className="form-stack">
              <Segmented<AiProvider>
                ariaLabel="默认服务"
                value={provider}
                onChange={setProvider}
                options={AI_PROVIDERS.map((item) => ({ value: item.value, label: item.label }))}
              />
              <span className="secondary form-hint">
                {AI_PROVIDERS.find((item) => item.value === provider)?.hint}
              </span>
            </div>
            <label>默认字幕</label>
            <Segmented<Mode>
              ariaLabel="默认字幕"
              value={mode}
              onChange={setMode}
              options={[
                { value: "translate_zh", label: "中文" },
                { value: "bilingual", label: "双语" },
                { value: "original", label: "原文" },
              ]}
            />
            <label>默认源语言</label>
            <Popup<string>
              ariaLabel="默认源语言"
              value={language}
              onChange={setLanguage}
              options={AI_LANGUAGES.map((item) => ({ value: item.value, label: item.label }))}
            />
            <label>默认范围</label>
            <Segmented<Scope>
              ariaLabel="默认范围"
              value={scope}
              onChange={setScope}
              options={[
                { value: "full", label: "边播边生成（整部）" },
                { value: "preview", label: "仅前 5 分钟" },
              ]}
            />
            <label className="top">无感自动生成</label>
            <div className="form-stack">
              <Segmented<"on" | "off">
                ariaLabel="播放时自动无感生成字幕"
                value={autoGenerate ? "on" : "off"}
                onChange={(v) => setAutoGenerate(v === "on")}
                options={[
                  { value: "on", label: "开启" },
                  { value: "off", label: "关闭" },
                ]}
              />
              <span className="secondary form-hint">播放无中文字幕的视频时，自动按当前进度流式生成并实时加载字幕</span>
            </div>
            {provider === "custom" && (
              <>
                <label htmlFor="ai-settings-url">自定义接口</label>
                <input
                  id="ai-settings-url"
                  className="field"
                  value={customBaseUrl}
                  placeholder="http://127.0.0.1:8000/v1/audio/transcriptions"
                  autoCapitalize="off"
                  spellCheck={false}
                  onChange={(event) => setCustomBaseUrl(event.target.value)}
                />
                <label htmlFor="ai-settings-model">自定义模型</label>
                <input
                  id="ai-settings-model"
                  className="field"
                  value={customModel}
                  placeholder="whisper-large-v3"
                  autoCapitalize="off"
                  spellCheck={false}
                  onChange={(event) => setCustomModel(event.target.value)}
                />
              </>
            )}
          </div>

          <div className="ai-key-list">
            <div className="ai-key-heading">
              <span>各服务 API 密钥</span>
              <span className="secondary">留空则保留已保存的密钥</span>
            </div>
            <div className="form-grid">
              {AI_PROVIDERS.map((item) => {
                const isSaved = !!loaded?.savedKeys[item.value];
                const isCleared = !!clearedKeys[item.value];
                const draft = keyInputs[item.value] ?? "";
                const placeholder = isCleared
                  ? "保存后将移除此密钥"
                  : isSaved
                    ? "已保存（留空不修改）"
                    : item.placeholder;
                return (
                  <div className="ai-key-row-wrap" key={item.value}>
                    <label htmlFor={`ai-key-${item.value}`}>
                      <span>{item.label}</span>
                      <span className={`status-dot ${isSaved && !isCleared ? "ok" : "off"}`} />
                    </label>
                    <div className="ai-key-col">
                      <div className="ai-key-field">
                        <input
                          id={`ai-key-${item.value}`}
                          className="field"
                          type="password"
                          value={draft}
                          placeholder={placeholder}
                          autoComplete="off"
                          onChange={(event) => {
                            const value = event.target.value;
                            setKeyInputs((prev) => ({ ...prev, [item.value]: value }));
                            if (value) {
                              setClearedKeys((prev) => ({ ...prev, [item.value]: false }));
                            }
                          }}
                        />
                        {isSaved && !isCleared && !draft && (
                          <button
                            type="button"
                            className="btn"
                            title={`清除 ${item.label} 密钥`}
                            onClick={() => setClearedKeys((prev) => ({ ...prev, [item.value]: true }))}
                          >
                            <Trash2 size={13} />
                            清除
                          </button>
                        )}
                      </div>
                      {item.keyUrl && (
                        <button
                          type="button"
                          className="form-link"
                          onClick={() => void openExternalUrl(item.keyUrl!)}
                        >
                          获取 {item.label} 密钥 <ExternalLink size={11} />
                        </button>
                      )}
                    </div>
                  </div>
                );
              })}
            </div>
          </div>

          <p className="form-note">密钥仅保存在 {SYSTEM.systemKeychain}中，不会上传到第三方（除您发起字幕转写所选的服务外）或参与多端同步。</p>
          {error && (
            <p className="form-error" role="alert">
              <CircleAlert size={14} />
              {error}
            </p>
          )}
        </div>
        <div className="sheet-footer">
          <button type="button" className="btn" onClick={onClose}>
            取消
          </button>
          <button type="submit" className="btn prominent" disabled={!loaded || saving}>
            {saving && <LoaderCircle className="spin" size={12} />}
            保存
          </button>
        </div>
      </form>
    </Sheet>
  );
}
