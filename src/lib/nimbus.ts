// Typed bridge to the Cove native backend. Outside the app, `?demo=1` serves fixture data.
import { listen } from "@tauri-apps/api/event";
import { invoke } from "@tauri-apps/api/core";
import { lookupNameOf, type MediaWork } from "./media";
import { createMovieLookups, type MovieLookup } from "./movieLookup";
import { isTauri } from "./native";
import { isWindows, primaryKey, SYSTEM } from "./platform";
import type { SongInfo } from "./media";
import {
  previewAccounts,
  previewEntries,
  previewFiles,
  previewMetadata,
  previewMusicMetadata,
  previewPlaylists,
  previewReading,
  previewRecent,
  previewSources,
} from "./preview";

export type Account = {
  id: string;
  provider: "local" | "webdav" | "smb" | "google_drive" | "onedrive" | "baidu" | "alidrive" | "quark";
  label: string;
  endpoint: string;
  username?: string;
  status: string;
};

export type AccountInput = {
  provider: Account["provider"];
  label: string;
  endpoint: string;
  username: string;
  password: string;
};

export type AppStatus = {
  platform: string;
  databaseReady: boolean;
  accountCount: number;
  baiduConfigured: boolean;
  tmdbConfigured: boolean;
  mpvAvailable: boolean;
};

/** What 设置 › 服务 has saved; secrets are only reported as saved. */
export type ServiceSettings = {
  baiduAppKey: string;
  baiduSecretKeySaved: boolean;
  baiduRedirectUri: string;
  defaultBaiduRedirectUri: string;
  tmdbTokenSaved: boolean;
  googleClientId: string;
  googleClientSecretSaved: boolean;
  onedriveClientId: string;
};

/** Settings by their NIMBUS_* names; an empty value removes the saved one, a name left out keeps it. */
export type ServiceSettingsChanges = Partial<
  Record<
    | "NIMBUS_BAIDU_APP_KEY"
    | "NIMBUS_BAIDU_SECRET_KEY"
    | "NIMBUS_BAIDU_REDIRECT_URI"
    | "NIMBUS_TMDB_READ_ACCESS_TOKEN"
    | "NIMBUS_GOOGLE_CLIENT_ID"
    | "NIMBUS_GOOGLE_CLIENT_SECRET"
    | "NIMBUS_ONEDRIVE_CLIENT_ID",
    string
  >
>;

export type MediaFile = {
  id: string;
  accountId: string;
  remotePath: string;
  cloudPath?: string;
  displayName: string;
  size: number;
  etag?: string;
  mimeType?: string;
  sourceId?: string;
  sourceIds?: string[];
  mediaKind?: "movie" | "music" | "document" | "course";
};

export type CloudEntry = {
  id: string;
  path: string;
  name: string;
  isDir: boolean;
  size: number;
  modifiedAt?: number | null;
};

export type MediaSource = {
  id: string;
  accountId: string;
  kind: "movie" | "music" | "document" | "course";
  remoteRoot: string;
  label: string;
  lastScanAt?: number;
};

export type ScanResult = {
  visitedDirectories: number;
  discoveredFiles: number;
  mediaFiles: number;
  truncated: boolean;
  /** Subfolders that could not be read and were skipped; what the library had in them stays. */
  skippedDirectories: string[];
};

export type PlayerTrack = { id: number; kind: "audio" | "sub"; title: string; language: string; selected: boolean };
export type PlayerStatus = {
  fileId?: string | null;
  error?: string | null;
  running: boolean;
  paused: boolean;
  eofReached: boolean;
  position: number;
  duration: number;
  speed: number;
  volume: number;
  subDelay: number;
  subScale: number;
  tracks: PlayerTrack[];
};
export type MusicMetadata = { title: string; artist: string; album: string; artworkUrl?: string; lyrics?: string; syncedLyrics?: string };
export type MovieMetadata = {
  tmdbId: number;
  mediaType: "movie" | "tv";
  title: string;
  originalTitle: string;
  year?: number;
  overview: string;
  rating: number;
  posterUrl?: string;
  genres: string[];
  cast: string[];
  /** The name it was looked up with; a work regrouped under another name needs a new lookup. */
  query?: string;
};
export type RecentPlayback = { fileId: string; position: number; duration: number; updatedAt: number };
export type ReadingProgress = {
  docKey: string;
  accountId: string;
  path: string;
  entryId: string;
  name: string;
  size: number;
  page: number;
  pageCount: number;
  updatedAt: number;
};

export type Playlist = { id: string; name: string; fileIds: string[]; updatedAt: number };

const APP_ONLY = "此操作需要在 Cove 桌面应用中使用";
export const demoEnabled = !isTauri() && new URLSearchParams(window.location.search).get("demo") === "1";
const demoAccounts: Account[] = demoEnabled ? previewAccounts : [];

function appOnly(message = APP_ONLY): never {
  throw new Error(message);
}

export async function getStatus(): Promise<AppStatus> {
  if (isTauri()) return invoke<AppStatus>("app_status");
  return {
    platform: "浏览器预览",
    databaseReady: true,
    accountCount: demoAccounts.length,
    baiduConfigured: false,
    tmdbConfigured: false,
    mpvAvailable: false,
  };
}

export async function getServiceSettings(): Promise<ServiceSettings> {
  if (isTauri()) return invoke<ServiceSettings>("service_settings_get");
  return {
    baiduAppKey: "",
    baiduSecretKeySaved: false,
    baiduRedirectUri: "",
    defaultBaiduRedirectUri: "http://127.0.0.1:53682/oauth/baidu/callback",
    tmdbTokenSaved: false,
    googleClientId: "",
    googleClientSecretSaved: false,
    onedriveClientId: "",
  };
}

/** Save the Baidu open-platform app and the TMDB token for builds without a .env. */
export async function saveServiceSettings(values: ServiceSettingsChanges): Promise<void> {
  if (isTauri()) return invoke<void>("service_settings_save", { values });
  appOnly();
}

export async function listAccounts(): Promise<Account[]> {
  if (isTauri()) return invoke<Account[]>("account_list");
  return [...demoAccounts];
}

export async function removeAccount(accountId: string): Promise<void> {
  if (isTauri()) return invoke<void>("account_remove", { accountId });
  appOnly();
}

export async function addAccount(input: AccountInput): Promise<Account> {
  if (isTauri()) return invoke<Account>("account_add", { input });
  appOnly("连接存储需要在 Cove 桌面应用中使用");
}

/** Sign in to Baidu in the browser; with `accountId`, renew that account's login in place. */
export async function connectBaidu(label: string, accountId?: string): Promise<Account> {
  if (isTauri()) return invoke<Account>("baidu_oauth_connect", { label, accountId: accountId ?? null });
  appOnly("百度网盘授权需要在 Cove 桌面应用中使用");
}

/** Whether Google Drive or OneDrive can sign in through the browser (an OAuth app is configured). */
export async function oauthAvailable(provider: string): Promise<boolean> {
  return isTauri() ? invoke<boolean>("oauth_available", { provider }) : false;
}

/** Sign in to Google Drive or OneDrive in the browser; with `accountId`, reconnect that account. */
export async function connectOAuth(provider: string, label: string, accountId?: string): Promise<Account> {
  if (isTauri()) return invoke<Account>("oauth_connect", { provider, label, accountId: accountId ?? null });
  appOnly("浏览器登录需要在 Cove 桌面应用中使用");
}

/** Stop a Baidu sign-in that is waiting for the browser. */
export async function cancelBaiduSignIn(): Promise<void> {
  if (isTauri()) return invoke<void>("baidu_oauth_cancel");
}

/** Save a new password or token for an account; its folders, progress and playlists stay. */
export async function updateAccountCredentials(accountId: string, username: string, password: string): Promise<Account> {
  if (isTauri()) return invoke<Account>("account_update_credentials", { accountId, username, password });
  appOnly("重新连接需要在 Cove 桌面应用中使用");
}

export async function listMediaFiles(): Promise<MediaFile[]> {
  if (isTauri()) return invoke<MediaFile[]>("media_file_list");
  return demoEnabled ? previewFiles : [];
}

export async function browseAccount(accountId: string, path: string): Promise<CloudEntry[]> {
  if (isTauri()) return invoke<CloudEntry[]>("account_browse", { accountId, path });
  if (demoEnabled) return previewEntries(path);
  appOnly("浏览文件需要在 Cove 桌面应用中使用");
}

export async function copyEntry(
  sourceAccountId: string,
  sourcePath: string,
  sourceEntryId: string,
  sourceIsDir: boolean,
  destinationAccountId: string,
  destinationPath: string,
): Promise<void> {
  if (isTauri()) {
    return invoke<void>("entry_copy", {
      sourceAccountId,
      sourcePath,
      sourceEntryId,
      sourceIsDir,
      destinationAccountId,
      destinationPath,
    });
  }
  appOnly();
}

export async function createFolder(accountId: string, parentPath: string, name: string): Promise<void> {
  if (isTauri()) return invoke<void>("folder_create", { accountId, parentPath, name });
  appOnly();
}

export async function listMediaSources(): Promise<MediaSource[]> {
  if (isTauri()) return invoke<MediaSource[]>("media_source_list");
  return demoEnabled ? previewSources : [];
}

export async function addMediaSource(
  accountId: string,
  kind: MediaSource["kind"],
  remoteRoot: string,
  label: string,
): Promise<MediaSource> {
  if (isTauri()) return invoke<MediaSource>("media_source_add", { accountId, kind, remoteRoot, label });
  appOnly("添加媒体文件夹需要在 Cove 桌面应用中使用");
}

export async function scanMediaSource(sourceId: string): Promise<ScanResult> {
  if (isTauri()) return invoke<ScanResult>("media_source_scan", { sourceId });
  appOnly("扫描需要在 Cove 桌面应用中使用");
}

export async function cancelMediaSourceScan(sourceId: string): Promise<boolean> {
  if (isTauri()) return invoke<boolean>("media_source_scan_cancel", { sourceId });
  return false;
}

export function isScanCancelled(cause: unknown): boolean {
  return (cause instanceof Error ? cause.message : String(cause)) === "已取消扫描";
}

export async function removeMediaSource(sourceId: string): Promise<void> {
  if (isTauri()) return invoke<void>("media_source_remove", { sourceId });
  appOnly();
}

export async function openNativePlayer(fileId: string, fromStart = false): Promise<void> {
  if (isTauri()) return invoke<void>("player_open_native", { fileId, fromStart });
  const file = previewFiles.find((item) => item.id === fileId);
  if (demoEnabled && file) return demoPlayer.open(file);
  appOnly("视频播放需要在 Cove 桌面应用中使用");
}

/** An open replaced by a newer one, or by a stop, rejects with this (player.rs `OPEN_CANCELLED`); it is not a failure. */
export function isOpenCancelled(cause: unknown) {
  return (cause instanceof Error ? cause.message : String(cause)) === "已取消旧播放请求";
}

export async function controlPlayer(action: string, value?: number): Promise<void> {
  if (isTauri()) return invoke<void>("player_control", { action, value });
  if (demoEnabled) demoPlayer.control(action, value);
}

export async function getPlayerStatus(): Promise<PlayerStatus> {
  if (isTauri()) return invoke<PlayerStatus>("player_status");
  return demoPlayer.snapshot();
}

export async function getCurrentPlayerFile(): Promise<MediaFile | null> {
  if (isTauri()) return invoke<MediaFile | null>("player_current_file");
  const id = demoPlayer.snapshot().fileId;
  return previewFiles.find((file) => file.id === id) ?? null;
}

export async function getPlayerPlaylist(): Promise<MediaFile[]> {
  if (isTauri()) return invoke<MediaFile[]>("player_playlist");
  return [];
}

/** Feed the system Now Playing widget (Control Center, media keys). */
export async function setNowPlayingInfo(info: {
  fileId: string;
  title: string;
  artist?: string;
  album?: string;
  artworkUrl?: string | null;
}): Promise<void> {
  if (isTauri()) {
    return invoke<void>("now_playing_info", {
      info: { artist: "", album: "", ...info, artworkUrl: info.artworkUrl ?? null },
    });
  }
}

export function subscribePlayer(callback: (status: PlayerStatus) => void) {
  if (!isTauri()) return demoPlayer.subscribe(callback);
  let disposed = false;
  let unlisten: (() => void) | undefined;
  listen<PlayerStatus>("nimbus-player-state", (event) => {
    if (!disposed) callback(event.payload);
  })
    .then((off) => {
      if (disposed) off();
      else unlisten = off;
    })
    .catch(() => undefined);
  void getPlayerStatus()
    .then((status) => {
      if (!disposed) callback(status);
    })
    .catch(() => undefined);
  return () => {
    disposed = true;
    unlisten?.();
  };
}

export function onPlayerStopped(callback: () => void) {
  if (!isTauri()) return demoPlayer.onStopped(callback);
  let disposed = false;
  let unlisten: (() => void) | undefined;
  listen("nimbus-player-stopped", () => callback())
    .then((off) => {
      if (disposed) off();
      else unlisten = off;
    })
    .catch(() => undefined);
  return () => {
    disposed = true;
    unlisten?.();
  };
}

export type PlayerError = { fileId: string; name: string; message: string };

/** A file the video controls opened could not play; by then they are hidden, so the library window reports it. */
export function onPlayerError(callback: (error: PlayerError) => void) {
  if (!isTauri()) return () => undefined;
  let disposed = false;
  let unlisten: (() => void) | undefined;
  listen<PlayerError>("nimbus-player-error", (event) => callback(event.payload))
    .then((off) => {
      if (disposed) off();
      else unlisten = off;
    })
    .catch(() => undefined);
  return () => {
    disposed = true;
    unlisten?.();
  };
}

/** The automatic playlists: song ids in order. */
export type SmartLists = { recentlyAdded: string[]; mostPlayed: string[]; recentlyPlayed: string[] };
export type SmartListKind = keyof SmartLists;

export async function listSmartLists(): Promise<SmartLists> {
  if (isTauri()) return invoke<SmartLists>("music_smart_lists");
  if (!demoEnabled) return { recentlyAdded: [], mostPlayed: [], recentlyPlayed: [] };
  const songs = previewFiles.filter((file) => file.mediaKind === "music").map((file) => file.id);
  return { recentlyAdded: songs.slice(-8).reverse(), mostPlayed: [songs[3], songs[17], songs[8]], recentlyPlayed: [songs[3], songs[40], songs[17], songs[8]] };
}

/** Song details already looked up, without lyrics, by file: what the 艺人 and 专辑 views group by. */
export async function listCachedMusic(): Promise<Record<string, SongInfo>> {
  if (isTauri()) return invoke<Record<string, SongInfo>>("music_metadata_cached");
  if (!demoEnabled) return {};
  // The preview has looked up every other song, so the 获取专辑信息 banner shows too.
  return Object.fromEntries(
    previewFiles.filter((file, index) => file.mediaKind === "music" && index % 2 === 0).map((file) => [file.id, previewMusicMetadata(file)]),
  );
}

export async function getMusicMetadata(fileId: string, refresh = false): Promise<MusicMetadata> {
  if (isTauri()) return invoke<MusicMetadata>("music_metadata", { fileId, refresh });
  const file = previewFiles.find((item) => item.id === fileId);
  if (demoEnabled && file) return previewMusicMetadata(file);
  return { title: "", artist: "", album: "" };
}

async function fetchMovieMetadata({ fileIds, refresh, lookupName, series }: MovieLookup): Promise<MovieMetadata> {
  const [fileId] = fileIds;
  if (isTauri()) {
    const metadata = await invoke<MovieMetadata>("movie_metadata", { fileId, fileIds, refresh: !!refresh, lookupName, series });
    return { ...metadata, genres: metadata.genres ?? [], cast: metadata.cast ?? [] };
  }
  if (demoEnabled && previewMetadata[fileId]) return previewMetadata[fileId];
  appOnly("影视资料匹配需要在 Cove 桌面应用中使用");
}

const movieLookups = createMovieLookups(fetchMovieMetadata);

/**
 * A work's film or series details: cached, concurrency-limited TMDB lookups shared by every poster in
 * view, the detail sheet and the library's filters. `match` looks the work up under a name the user typed
 * (修正匹配), which the work keeps from then on; `background` prefetches behind what is on screen.
 */
export function getMovieMetadata(work: MediaWork, { match, background }: { match?: string; background?: boolean } = {}) {
  return movieLookups.lookup({
    fileIds: work.files.map((file) => file.id),
    lookupName: match ?? lookupNameOf(work),
    series: work.isSeries,
    refresh: match !== undefined,
    background,
  });
}

// The preview keeps marks in memory, like the app keeps them in its library.
let previewRecentStore: RecentPlayback[] = demoEnabled ? [...previewRecent] : [];

export async function listRecentPlayback(): Promise<RecentPlayback[]> {
  if (isTauri()) return invoke<RecentPlayback[]>("playback_recent");
  return [...previewRecentStore];
}

/** Mark videos watched to the end, or not watched at all. */
export async function markWatched(fileIds: string[], watched: boolean): Promise<void> {
  if (isTauri()) return invoke("playback_mark", { fileIds, watched });
  const now = Math.floor(Date.now() / 1000);
  const ids = new Set(fileIds);
  previewRecentStore = previewRecentStore.filter((item) => !ids.has(item.fileId));
  if (watched) previewRecentStore.push(...fileIds.map((fileId, index) => ({ fileId, position: 0, duration: 0, updatedAt: now - fileIds.length + 1 + index })));
}

export async function listCachedMovies(): Promise<Record<string, MovieMetadata>> {
  if (isTauri()) return invoke<Record<string, MovieMetadata>>("metadata_cached_movies");
  return demoEnabled ? previewMetadata : {};
}

export async function clearMetadataCache(): Promise<void> {
  movieLookups.clear();
  if (isTauri()) await invoke("metadata_cache_clear");
}

/** Interface size: one page zoom for both windows, set from 显示 › 放大 / 缩小 or Settings. */
export type UiZoom = { level: number; levels: number[] };

const demoZoom: UiZoom = { level: 1, levels: [1, 1.1, 1.2, 1.3, 1.4] };
const demoZoomListeners = new Set<(level: number) => void>();

export async function getUiZoom(): Promise<UiZoom> {
  if (isTauri()) return invoke<UiZoom>("ui_zoom_get");
  return { ...demoZoom };
}

export async function setUiZoom(level: number): Promise<UiZoom> {
  if (isTauri()) return invoke<UiZoom>("ui_zoom_set", { level });
  demoZoom.level = level;
  demoZoomListeners.forEach((listener) => listener(level));
  return { ...demoZoom };
}

export function onUiZoom(callback: (level: number) => void) {
  if (!isTauri()) {
    demoZoomListeners.add(callback);
    return () => void demoZoomListeners.delete(callback);
  }
  let disposed = false;
  let unlisten: (() => void) | undefined;
  listen<number>("ui-zoom", (event) => callback(event.payload))
    .then((off) => {
      if (disposed) off();
      else unlisten = off;
    })
    .catch(() => undefined);
  return () => {
    disposed = true;
    unlisten?.();
  };
}

/**
 * Follow the interface size in this window. The native app zooms the page itself; the page only
 * needs the level to keep the toolbar at its native height, centred on the window buttons.
 * ⇧⌘= ("⌘+") reaches the page because the menu's ⌘= does not match it.
 */
export function installUiZoom() {
  const root = document.documentElement;
  let current = demoZoom;
  const show = (level: number) => {
    current = { ...current, level };
    root.style.setProperty("--ui-zoom", String(level));
    // The browser preview has no page zoom; CSS zoom stands in for it.
    if (!isTauri()) root.style.setProperty("zoom", String(level));
  };
  void getUiZoom()
    .then((zoom) => {
      current = zoom;
      show(zoom.level);
    })
    .catch(() => undefined);
  onUiZoom(show);
  window.addEventListener("keydown", (event) => {
    if (!primaryKey(event) || (isWindows ? event.metaKey : event.ctrlKey) || event.altKey) return;
    // "⌘+" is ⇧⌘= on the keyboard: match the character and, to be safe, the physical key.
    const plus = event.key === "+" || (event.shiftKey && event.code === "Equal");
    const keys: Record<string, number> = { "=": 1, "-": -1, "0": 0 };
    const direction = plus ? 1 : isTauri() ? undefined : keys[event.key];
    if (direction === undefined) return;
    event.preventDefault();
    const index = current.levels.indexOf(current.level);
    const next = direction === 0 ? 1 : current.levels[Math.min(Math.max(index + direction, 0), current.levels.length - 1)];
    if (next !== undefined && next !== current.level) void setUiZoom(next).catch(() => undefined);
  });
}

export async function playStorageFile(
  accountId: string,
  path: string,
  name: string,
  entryId?: string,
  siblings?: CloudEntry[],
): Promise<string> {
  if (isTauri()) {
    return invoke<string>("storage_play_file", {
      accountId,
      path,
      name,
      entryId: entryId ?? null,
      siblings: siblings ?? null,
    });
  }
  appOnly("直接播放需要在 Cove 桌面应用中使用");
}

export type AiSubtitleConfig = {
  provider: "siliconflow" | "groq" | "openai" | "custom";
  apiKey: string;
  baseUrl?: string;
  model?: string;
  mode: "original" | "translate_zh" | "bilingual";
  scope: "full" | "preview";
  language?: string;
};

export type SubtitleProgress = { fileId: string; stage: string; percent: number; message: string };
export type SubtitleResult = { fileId: string; srtPath: string; segmentCount: number; applied: boolean };
export type AiSubtitleSettings = {
  provider: AiSubtitleConfig["provider"];
  mode: AiSubtitleConfig["mode"];
  scope: AiSubtitleConfig["scope"];
  language: string;
  customBaseUrl: string;
  customModel: string;
  autoGenerate: boolean;
  savedKeys: Record<string, boolean>;
};
export type AiSubtitleSettingsPatch = {
  provider?: AiSubtitleConfig["provider"];
  mode?: AiSubtitleConfig["mode"];
  scope?: AiSubtitleConfig["scope"];
  language?: string;
  customBaseUrl?: string;
  customModel?: string;
  autoGenerate?: boolean;
  apiKeys?: Record<string, string>;
};

export async function generateAiSubtitles(fileId: string, config: AiSubtitleConfig): Promise<SubtitleResult> {
  if (isTauri()) return invoke<SubtitleResult>("ai_subtitles_generate", { fileId, config });
  appOnly();
}

export async function cancelAiSubtitles(fileId: string): Promise<boolean> {
  if (isTauri()) return invoke<boolean>("ai_subtitles_cancel", { fileId });
  return false;
}

export async function deleteAiSubtitles(fileId: string): Promise<boolean> {
  if (isTauri()) return invoke<boolean>("ai_subtitles_delete", { fileId });
  return false;
}

export async function getAiSubtitleStatus(fileId: string): Promise<SubtitleProgress | null> {
  if (isTauri()) return invoke<SubtitleProgress | null>("ai_subtitles_status", { fileId });
  return null;
}

export function onAiSubtitlesProgress(callback: (progress: SubtitleProgress) => void) {
  return listenNative<SubtitleProgress>("ai-subtitles-progress", callback);
}

export async function getAiSubtitleSettings(): Promise<AiSubtitleSettings> {
  if (isTauri()) return invoke<AiSubtitleSettings>("ai_subtitle_settings_get");
  return {
    provider: "siliconflow",
    mode: "translate_zh",
    scope: "full",
    language: "auto",
    customBaseUrl: "",
    customModel: "",
    autoGenerate: true,
    savedKeys: {},
  };
}

export async function saveAiSubtitleSettings(patch: AiSubtitleSettingsPatch): Promise<AiSubtitleSettings> {
  if (isTauri()) return invoke<AiSubtitleSettings>("ai_subtitle_settings_save", { patch });
  appOnly(`密钥只保存在 ${SYSTEM.systemKeychain}中`);
}

export async function getCachedAiSubtitles(fileId: string): Promise<string | null> {
  if (isTauri()) return invoke<string | null>("ai_subtitles_cached", { fileId });
  return null;
}

export async function openExternalUrl(url: string): Promise<void> {
  if (isTauri()) return invoke<void>("open_external_url", { url });
  window.open(url, "_blank", "noopener,noreferrer");
}

export async function openNativePath(path: string): Promise<void> {
  if (isTauri()) return invoke<void>("open_native_path", { path });
  appOnly();
}

export async function revealNativePath(path: string): Promise<void> {
  if (isTauri()) return invoke<void>("reveal_native_path", { path });
  appOnly();
}

export async function readTextPreview(path: string): Promise<string> {
  if (isTauri()) return invoke<string>("read_text_preview", { path });
  appOnly("预览文件内容需要在 Cove 桌面应用中使用");
}

/* ---------- Documents: PDFs open in the native PDFKit reader, which remembers the page ---------- */

export async function openDocument(accountId: string, path: string, name: string, entryId?: string, size?: number): Promise<ReadingProgress> {
  if (isTauri()) return invoke<ReadingProgress>("document_open", { accountId, path, name, entryId: entryId ?? null, size: size ?? null });
  appOnly("阅读 PDF 需要在 Cove 桌面应用中使用");
}

export async function openDocumentFile(fileId: string): Promise<ReadingProgress> {
  if (isTauri()) return invoke<ReadingProgress>("document_open_file", { fileId });
  appOnly("阅读 PDF 需要在 Cove 桌面应用中使用");
}

export async function listReadingProgress(): Promise<ReadingProgress[]> {
  if (isTauri()) return invoke<ReadingProgress[]>("document_progress_list");
  return demoEnabled ? previewReading : [];
}

export function onReadingProgress(callback: (progress: ReadingProgress) => void) {
  if (!isTauri()) return () => undefined;
  let disposed = false;
  let unlisten: (() => void) | undefined;
  listen<ReadingProgress>("reading-progress", (event) => callback(event.payload))
    .then((off) => {
      if (disposed) off();
      else unlisten = off;
    })
    .catch(() => undefined);
  return () => {
    disposed = true;
    unlisten?.();
  };
}

/* ---------- Offline: videos downloaded from the cloud to watch without streaming ---------- */

export type OfflineState = "queued" | "downloading" | "done" | "failed" | "cancelled";
export type OfflineProgress = { fileId: string; state: OfflineState; received: number; total: number; message?: string };

// The preview simulates downloads so the interface can be exercised without the app.
const previewOffline = new Map<string, OfflineProgress>();
const previewOfflineListeners = new Set<(progress: OfflineProgress) => void>();
function previewOfflineEmit(progress: OfflineProgress) {
  if (progress.state === "cancelled") previewOffline.delete(progress.fileId);
  else previewOffline.set(progress.fileId, progress);
  previewOfflineListeners.forEach((listener) => listener(progress));
}

export async function downloadOffline(fileIds: string[]): Promise<number> {
  if (isTauri()) return invoke<number>("offline_download", { fileIds });
  const fresh = fileIds.filter((id) => !previewOffline.has(id));
  fresh.forEach((fileId, index) => {
    const total = previewFiles.find((file) => file.id === fileId)?.size ?? 1_000_000;
    previewOfflineEmit({ fileId, state: "queued", received: 0, total });
    [1, 2, 3, 4].forEach((step) =>
      window.setTimeout(() => {
        if (!previewOffline.has(fileId)) return;
        previewOfflineEmit({ fileId, state: step === 4 ? "done" : "downloading", received: (total * step) / 4, total });
      }, (index * 4 + step) * 400),
    );
  });
  return fresh.length;
}

export async function cancelOffline(fileIds: string[]): Promise<void> {
  if (isTauri()) return invoke("offline_cancel", { fileIds });
  fileIds.forEach((fileId) => previewOfflineEmit({ fileId, state: "cancelled", received: 0, total: 0 }));
}

export async function removeOffline(fileIds: string[]): Promise<void> {
  if (isTauri()) return invoke("offline_remove", { fileIds });
  fileIds.forEach((fileId) => previewOfflineEmit({ fileId, state: "cancelled", received: 0, total: 0 }));
}

export async function listOffline(): Promise<OfflineProgress[]> {
  if (isTauri()) return invoke<OfflineProgress[]>("offline_list");
  return [...previewOffline.values()];
}

export function onOfflineProgress(callback: (progress: OfflineProgress) => void) {
  if (!isTauri()) {
    previewOfflineListeners.add(callback);
    return () => {
      previewOfflineListeners.delete(callback);
    };
  }
  let disposed = false;
  let unlisten: (() => void) | undefined;
  listen<OfflineProgress>("offline-progress", (event) => callback(event.payload))
    .then((off) => {
      if (disposed) off();
      else unlisten = off;
    })
    .catch(() => undefined);
  return () => {
    disposed = true;
    unlisten?.();
  };
}

/** Play through these files in order (a course): the video controls step and list by them. */
export async function setPlayerPlaylist(fileIds: string[]): Promise<void> {
  if (isTauri()) return invoke("player_set_playlist", { fileIds });
}

/** The video window entered or left the floating mini-player. */
export function onPlayerFloating(callback: (floating: boolean) => void) {
  if (!isTauri()) return () => undefined;
  let disposed = false;
  let unlisten: (() => void) | undefined;
  listen<boolean>("player-floating", (event) => callback(event.payload))
    .then((off) => {
      if (disposed) off();
      else unlisten = off;
    })
    .catch(() => undefined);
  return () => {
    disposed = true;
    unlisten?.();
  };
}

/** A media folder scan, manual or in the background, as the native side reports it. */
export type SourceScanEvent = {
  sourceId: string;
  phase: "started" | "progress" | "finished" | "failed" | "cancelled";
  background: boolean;
  added: number;
  removed: number;
  visitedDirectories?: number;
  discoveredFiles?: number;
  message?: string;
};

export function onSourceScan(callback: (event: SourceScanEvent) => void) {
  if (!isTauri()) return () => undefined;
  let disposed = false;
  let unlisten: (() => void) | undefined;
  listen<SourceScanEvent>("source-scan", (event) => callback(event.payload))
    .then((off) => {
      if (disposed) off();
      else unlisten = off;
    })
    .catch(() => undefined);
  return () => {
    disposed = true;
    unlisten?.();
  };
}

/* ---------- Playlists: ordered lists of library songs, kept in the library database ---------- */

// The browser preview keeps playlists in memory so the layout can be exercised without the app.
let previewPlaylistStore: Playlist[] = demoEnabled ? previewPlaylists.map((playlist) => ({ ...playlist, fileIds: [...playlist.fileIds] })) : [];
const now = () => Math.floor(Date.now() / 1000);

export async function listPlaylists(): Promise<Playlist[]> {
  if (isTauri()) return invoke<Playlist[]>("playlist_list");
  return previewPlaylistStore.map((playlist) => ({ ...playlist, fileIds: [...playlist.fileIds] }));
}

export async function createPlaylist(name: string, fileIds: string[] = []): Promise<Playlist> {
  if (isTauri()) return invoke<Playlist>("playlist_create", { name, fileIds });
  const playlist = { id: `playlist-${Date.now()}`, name: name.trim(), fileIds: [...new Set(fileIds)], updatedAt: now() };
  previewPlaylistStore = [...previewPlaylistStore, playlist];
  return { ...playlist, fileIds: [...playlist.fileIds] };
}

export async function renamePlaylist(id: string, name: string): Promise<void> {
  if (isTauri()) return invoke("playlist_rename", { id, name });
  previewPlaylistStore = previewPlaylistStore.map((playlist) => (playlist.id === id ? { ...playlist, name: name.trim(), updatedAt: now() } : playlist));
}

export async function deletePlaylist(id: string): Promise<void> {
  if (isTauri()) return invoke("playlist_delete", { id });
  previewPlaylistStore = previewPlaylistStore.filter((playlist) => playlist.id !== id);
}

export async function setPlaylistItems(id: string, fileIds: string[]): Promise<void> {
  if (isTauri()) return invoke("playlist_set_items", { id, fileIds });
  previewPlaylistStore = previewPlaylistStore.map((playlist) => (playlist.id === id ? { ...playlist, fileIds: [...fileIds], updatedAt: now() } : playlist));
}

/* ---------- Browser preview player: simulates libmpv for layout QA ---------- */

function createDemoPlayer() {
  const idle: PlayerStatus = {
    fileId: null,
    running: false,
    paused: false,
    eofReached: false,
    position: 0,
    duration: 0,
    speed: 1,
    volume: 70,
    subDelay: 0,
    subScale: 1,
    tracks: [],
  };
  let status: PlayerStatus = { ...idle };
  let timer: number | undefined;
  const listeners = new Set<(status: PlayerStatus) => void>();
  const stopped = new Set<() => void>();
  const emit = () => listeners.forEach((listener) => listener({ ...status }));
  const tick = () => {
    if (!status.fileId || status.paused || status.eofReached) return;
    status.position = Math.min(status.duration, status.position + 0.5 * status.speed);
    if (status.position >= status.duration) {
      status.eofReached = true;
      status.paused = true;
    }
    emit();
  };
  return {
    snapshot: () => ({ ...status }),
    open(file: MediaFile) {
      const seed = [...file.id].reduce((sum, char) => sum + char.charCodeAt(0), 0);
      status = {
        ...idle,
        fileId: file.id,
        running: true,
        duration: 150 + (seed % 90),
        volume: status.volume || idle.volume,
        tracks:
          file.mediaKind === "music"
            ? []
            : [
                { id: 1, kind: "audio", title: "国语 5.1", language: "chi", selected: true },
                { id: 2, kind: "audio", title: "原声", language: "und", selected: false },
                { id: 1, kind: "sub", title: "中英双语", language: "zh", selected: true },
                { id: 2, kind: "sub", title: "English", language: "eng", selected: false },
              ],
      };
      window.clearInterval(timer);
      timer = window.setInterval(tick, 500);
      emit();
    },
    control(action: string, value?: number) {
      if (!status.fileId) return;
      if (action === "stop") {
        window.clearInterval(timer);
        status = { ...idle, volume: status.volume };
        emit();
        stopped.forEach((callback) => callback());
        return;
      }
      if (action === "play_pause") status.paused = !status.paused;
      if (action === "play") status.paused = false;
      if (action === "pause") status.paused = true;
      if (action === "seek") status.position = Math.max(0, status.position + (value ?? 0));
      if (action === "seek_absolute") status.position = Math.max(0, value ?? 0);
      if (action === "volume") status.volume = Math.max(0, Math.min(100, value ?? 100));
      if (action === "speed") status.speed = value ?? 1;
      if (action === "sub_delay") status.subDelay = Math.max(-60, Math.min(60, value ?? 0));
      if (action === "sub_scale") status.subScale = Math.max(0.5, Math.min(2.5, value ?? 1));
      if (action === "subtitle") {
        status.tracks = status.tracks.map((track) =>
          track.kind === "sub" ? { ...track, selected: track.id === value } : track,
        );
      }
      if (action === "audio") {
        status.tracks = status.tracks.map((track) =>
          track.kind === "audio" ? { ...track, selected: track.id === value } : track,
        );
      }
      if (action.startsWith("seek")) {
        status.position = Math.min(status.position, status.duration);
        status.eofReached = status.position >= status.duration;
      }
      emit();
    },
    subscribe(listener: (status: PlayerStatus) => void) {
      listeners.add(listener);
      listener({ ...status });
      return () => {
        listeners.delete(listener);
      };
    },
    onStopped(callback: () => void) {
      stopped.add(callback);
      return () => {
        stopped.delete(callback);
      };
    },
  };
}

const demoPlayer = createDemoPlayer();

export type SyncDevice = { id?: string; name: string; syncedAt: number };

/** Sync between computers (sync.rs): where the shared folder is and how the last round went. */
export type SyncStatus = {
  /** The account holding the sync folder; null when sync is off. */
  accountId: string | null;
  folder: string;
  deviceName: string;
  lastSyncAt: number | null;
  lastError: string | null;
  /** The other computers whose files were in the folder last time. */
  devices: SyncDevice[];
  running: boolean;
};

export async function getSyncStatus(): Promise<SyncStatus> {
  if (isTauri()) return invoke<SyncStatus>("sync_status");
  return { accountId: null, folder: "/Cove 同步", deviceName: "浏览器预览", lastSyncAt: null, lastError: null, devices: [], running: false };
}

/** Turn sync on (an account and a folder on it) or off (`accountId` null). */
export async function configureSync(accountId: string | null, folder: string, deviceName: string): Promise<SyncStatus> {
  if (isTauri()) return invoke<SyncStatus>("sync_configure", { accountId, folder, deviceName });
  appOnly();
}

export async function syncNow(): Promise<SyncStatus> {
  if (isTauri()) return invoke<SyncStatus>("sync_now");
  appOnly();
}

/** A sync round "started", "finished" or "failed". */
export function onSyncState(callback: (phase: "started" | "finished" | "failed") => void) {
  return listenNative<"started" | "finished" | "failed">("sync-state", callback);
}

/** Another computer's changes were merged into this library. */
export function onSyncApplied(callback: () => void) {
  return listenNative<null>("sync-applied", () => callback());
}

function listenNative<T>(name: string, callback: (payload: T) => void) {
  if (!isTauri()) return () => undefined;
  let disposed = false;
  let unlisten: (() => void) | undefined;
  listen<T>(name, (event) => callback(event.payload))
    .then((off) => {
      if (disposed) off();
      else unlisten = off;
    })
    .catch(() => undefined);
  return () => {
    disposed = true;
    unlisten?.();
  };
}
