export type AiProvider = "siliconflow" | "groq" | "openai" | "custom";
export type AiLanguage = "auto" | "zh" | "en" | "ja" | "ko" | "yue" | "fr" | "de" | "es" | "ru";

const PROVIDERS: readonly string[] = ["siliconflow", "groq", "openai", "custom"];

export const AI_PROVIDERS: readonly {
  value: AiProvider;
  label: string;
  model: string;
  keyUrl?: string;
  hint: string;
  placeholder: string;
}[] = [
  { value: "siliconflow", label: "硅基流动", model: "FunAudioLLM/SenseVoiceSmall", keyUrl: "https://cloud.siliconflow.cn/", hint: "国内网络可直接使用", placeholder: "sk-…" },
  { value: "groq", label: "Groq", model: "whisper-large-v3", keyUrl: "https://console.groq.com/keys", hint: "速度快，提供免费额度", placeholder: "gsk_…" },
  { value: "openai", label: "OpenAI", model: "whisper-1", hint: "官方 Whisper 接口", placeholder: "sk-…" },
  { value: "custom", label: "自定义", model: "", hint: "兼容 OpenAI 的本地或自建服务", placeholder: "可选" },
];

export const AI_LANGUAGES: readonly { value: AiLanguage; label: string }[] = [
  { value: "auto", label: "自动检测" },
  { value: "en", label: "英语" },
  { value: "ja", label: "日语" },
  { value: "ko", label: "韩语" },
  { value: "zh", label: "中文（普通话）" },
  { value: "yue", label: "粤语" },
  { value: "fr", label: "法语" },
  { value: "de", label: "德语" },
  { value: "es", label: "西班牙语" },
  { value: "ru", label: "俄语" },
];

function isProvider(value: string | null): value is AiProvider {
  return value !== null && PROVIDERS.includes(value);
}

export function providerLabel(provider: string): string {
  return AI_PROVIDERS.find((item) => item.value === provider)?.label ?? provider;
}

export function aiLanguageLabel(language: string): string {
  return AI_LANGUAGES.find((item) => item.value === language)?.label ?? language;
}

/** Only the custom service takes an endpoint; built-in services always use their own address. */
export function aiEndpoint(provider: AiProvider, baseUrl: string): string | undefined {
  return provider === "custom" ? baseUrl.trim() || undefined : undefined;
}

/**
 * The service the saved key belongs to, so it is only ever offered to that service.
 * A key saved before the owner was recorded belongs to the last built-in service used
 * (the default one if none was recorded); a custom endpoint never inherits it.
 */
export function savedKeyOwner(recorded: string | null, lastProvider: string | null): AiProvider | null {
  if (isProvider(recorded)) return recorded;
  const fallback = lastProvider ?? "siliconflow";
  return isProvider(fallback) && fallback !== "custom" ? fallback : null;
}
