// Pure appearance helpers: light/dark/system mode and brand accent presets.
// Zero imports so Node unit tests can transpile this module standalone.

export type ThemeMode = "system" | "light" | "dark";
export type AccentPreset = "amber" | "ocean" | "coral" | "jade";

export const THEME_STORAGE_KEY = "cove-theme";
export const ACCENT_STORAGE_KEY = "cove-accent";

export type AccentOption = {
  id: AccentPreset;
  label: string;
  swatchLight: string;
  swatchDark: string;
};

export const ACCENT_PRESETS: readonly AccentOption[] = [
  { id: "amber", label: "琥珀金", swatchLight: "#b8560d", swatchDark: "#f0943e" },
  { id: "ocean", label: "海湾青", swatchLight: "#0c7489", swatchDark: "#38bdf8" },
  { id: "coral", label: "影院红", swatchLight: "#c93347", swatchDark: "#f46677" },
  { id: "jade", label: "翡翠绿", swatchLight: "#157f55", swatchDark: "#42d392" },
];

export function normalizeThemeMode(raw: unknown): ThemeMode {
  if (raw === "light" || raw === "dark") return raw;
  return "system";
}

export function normalizeAccent(raw: unknown): AccentPreset {
  if (raw === "amber" || raw === "ocean" || raw === "coral" || raw === "jade") return raw;
  return "amber";
}

export function metaColorSchemeFor(mode: ThemeMode): "light dark" | "light" | "dark" {
  return mode === "system" ? "light dark" : mode;
}

export function themeColorFor(mode: ThemeMode, systemDark: boolean): string {
  const dark = mode === "dark" || (mode === "system" && systemDark);
  return dark ? "#0c0e13" : "#eef0f4";
}

export function loadThemeMode(): ThemeMode {
  try {
    return typeof localStorage === "undefined" ? "system" : normalizeThemeMode(localStorage.getItem(THEME_STORAGE_KEY));
  } catch {
    return "system";
  }
}

export function loadAccent(): AccentPreset {
  try {
    return typeof localStorage === "undefined" ? "amber" : normalizeAccent(localStorage.getItem(ACCENT_STORAGE_KEY));
  } catch {
    return "amber";
  }
}

export function saveThemeMode(mode: ThemeMode) {
  try {
    if (typeof localStorage === "undefined") return;
    if (mode === "system") localStorage.removeItem(THEME_STORAGE_KEY);
    else localStorage.setItem(THEME_STORAGE_KEY, mode);
  } catch {
    // Storage may be unavailable; still apply live.
  }
}

export function saveAccent(accent: AccentPreset) {
  try {
    if (typeof localStorage === "undefined") return;
    localStorage.setItem(ACCENT_STORAGE_KEY, accent);
  } catch {
    // Storage may be unavailable; still apply live.
  }
}

export function systemPrefersDark(): boolean {
  try {
    return typeof window !== "undefined" && typeof window.matchMedia === "function"
      ? window.matchMedia("(prefers-color-scheme: dark)").matches
      : false;
  } catch {
    return false;
  }
}

export function applyAppearance(mode: ThemeMode, accent: AccentPreset, options?: { pinDark?: boolean }) {
  if (typeof document === "undefined") return;
  const root = document.documentElement;
  root.dataset.accent = accent;
  if (options?.pinDark) return;

  if (mode === "system") delete root.dataset.theme;
  else root.dataset.theme = mode;

  const schemeMeta = document.querySelector<HTMLMetaElement>('meta[name="color-scheme"]');
  if (schemeMeta) schemeMeta.content = metaColorSchemeFor(mode);

  const themeMeta = document.querySelector<HTMLMetaElement>('meta[name="theme-color"]');
  if (themeMeta) themeMeta.content = themeColorFor(mode, systemPrefersDark());
}

export function subscribeAppearanceStorage(onChange: (mode: ThemeMode, accent: AccentPreset) => void): () => void {
  if (typeof window === "undefined") return () => undefined;
  const listener = (event: StorageEvent) => {
    if (event.key !== THEME_STORAGE_KEY && event.key !== ACCENT_STORAGE_KEY && event.key !== null) return;
    onChange(loadThemeMode(), loadAccent());
  };
  window.addEventListener("storage", listener);
  return () => window.removeEventListener("storage", listener);
}
