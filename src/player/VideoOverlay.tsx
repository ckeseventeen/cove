import { useEffect, useMemo, useRef, useState } from "react";
import { Captions, ChevronLeft, ListVideo, LoaderCircle, Pause, PictureInPicture2, Play, Sparkles, Trash2, Volume1, Volume2, VolumeX } from "lucide-react";
import { buildMovieWorks, cleanWorkTitle, compareSeasons, displayTitleOf, episodeLabel, episodeNumberOf, episodeOf, lookupNameOf, seasonLabel, seasonOf, videoQueue } from "../lib/media";
import { formatClock } from "../lib/format";
import { isEditableTarget, onMenuAction, showContextMenu, type MenuEntry } from "../lib/native";
import { isWindows, onlyPrimaryKey, shortcutLabel } from "../lib/platform";
import {
  cancelAiSubtitles,
  controlPlayer,
  deleteAiSubtitles,
  generateAiSubtitles,
  getAiSubtitleStatus,
  getCachedAiSubtitles,
  getCurrentPlayerFile,
  getMovieMetadata,
  getPlayerPlaylist,
  getPlayerStatus,
  isOpenCancelled,
  listMediaFiles,
  onAiSubtitlesProgress,
  onSourceScan,
  onSyncApplied,
  openNativePlayer,
  onPlayerFloating,
  setNowPlayingInfo,
  subscribePlayer,
  type AiSubtitleConfig,
  type MediaFile,
  type MovieMetadata,
  type PlayerStatus,
  type PlayerTrack,
  type SubtitleProgress,
  type SubtitleResult,
} from "../lib/nimbus";
import {
  clampSubDelay,
  clampSubScale,
  formatSpeed,
  formatSubDelay,
  formatSubScale,
  SPEEDS,
  stepSpeed,
  trackLabel,
  unmuteVolume,
} from "../lib/playback";
import { Slider } from "../ui/controls";
import { MenuHost } from "../ui/MenuHost";
import { isModalOpen, useTopmostEscape } from "../ui/Sheet";
import { WindowControls } from "../ui/WindowControls";
import { AiSubtitlesSheet } from "./AiSubtitlesSheet";
import { EMPTY_STATUS } from "./statusStore";


/** SF Symbols-style "go backward / forward 10 seconds" glyph. */
function SkipIcon({ forward }: { forward?: boolean }) {
  return (
    <svg width="24" height="24" viewBox="0 0 24 24" fill="none" aria-hidden="true">
      <g transform={forward ? undefined : "translate(24 0) scale(-1 1)"} stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round">
        <path d="M12 3.5a8.5 8.5 0 1 0 8.5 8.5" />
        <path d="M9.6 1.4 12 3.5 9.6 5.6" />
      </g>
      <text x="12" y="12.6" textAnchor="middle" dominantBaseline="middle" fontSize="7.4" fontWeight="700" fill="currentColor">
        10
      </text>
    </svg>
  );
}

/** Episode picker that opens above the controls: seasons as tabs, episodes as a grid. */
function EpisodePanel({
  queue,
  current,
  isSeries,
  switching,
  onPick,
  onClose,
}: {
  queue: MediaFile[];
  current: MediaFile;
  isSeries: boolean;
  switching: boolean;
  onPick: (file: MediaFile) => void;
  onClose: () => void;
}) {
  const seasons = useMemo(() => [...new Set(queue.map(seasonOf))].sort(compareSeasons), [queue]);
  const [season, setSeason] = useState(() => seasonOf(current));
  const list = useRef<HTMLDivElement>(null);
  useTopmostEscape(true, onClose);
  const shown = seasons.length > 1 ? queue.filter((file) => seasonOf(file) === season) : queue;
  // Air dates and halves ("第1期上") show their label in a list instead.
  const numbered = isSeries && shown.every((file) => (episodeNumberOf(file) ?? 0) > 0);

  useEffect(() => {
    list.current?.querySelector<HTMLElement>("[aria-current='true']")?.scrollIntoView({ block: "nearest" });
  }, [season]);

  return (
    <div className="episode-panel" role="dialog" aria-label={isSeries ? "选集" : "播放列表"}>
      <div className="episode-header">
        <strong>{isSeries ? "选集" : "播放列表"}</strong>
        <span>{isSeries ? `共 ${shown.length} 集` : `${queue.length} 个视频`}</span>
      </div>
      {seasons.length > 1 && (
        <div className="episode-seasons" role="tablist" aria-label="季">
          {seasons.map((item) => (
            <button key={item} role="tab" aria-selected={item === season} onClick={() => setSeason(item)}>
              {seasonLabel(item)}
            </button>
          ))}
        </div>
      )}
      <div ref={list} className={numbered ? "episode-grid" : "episode-list"}>
        {shown.map((file) => {
          const position = queue.indexOf(file);
          const name = cleanWorkTitle(file.displayName) || file.displayName;
          const isCurrent = file.id === current.id;
          return (
            <button
              key={file.id}
              aria-current={isCurrent}
              disabled={switching}
              title={isSeries ? `${episodeLabel(file, position)} · ${file.displayName}` : file.displayName}
              onClick={() => (isCurrent ? onClose() : onPick(file))}
            >
              {numbered ? episodeOf(file) : <span className="truncate">{isSeries ? episodeLabel(file, position) : name}</span>}
            </button>
          );
        })}
      </div>
    </div>
  );
}

/** Subtitle track selector, timing/size tuner, and smart subtitle actions above the HUD. */
function SubtitlePanel({
  tracks,
  subDelay,
  subScale,
  cachedSrt,
  aiProgress,
  aiError,
  onSelectTrack,
  onDelay,
  onScale,
  onOpenAi,
  onCancelAi,
  onDeleteAi,
  onClose,
}: {
  tracks: PlayerTrack[];
  subDelay: number;
  subScale: number;
  cachedSrt: string | null;
  aiProgress: SubtitleProgress | null;
  aiError: string | null;
  onSelectTrack: (trackId: number) => void;
  onDelay: (seconds: number) => void;
  onScale: (scale: number) => void;
  onOpenAi: () => void;
  onCancelAi: () => void;
  onDeleteAi: () => void;
  onClose: () => void;
}) {
  useTopmostEscape(true, onClose);
  const anySelected = tracks.some((track) => track.selected);

  return (
    <div className="episode-panel subtitle-panel" role="dialog" aria-label="字幕设置">
      <div className="episode-header">
        <strong>字幕</strong>
        <span>{aiProgress ? `AI 生成中 ${aiProgress.percent}%` : cachedSrt ? "含 AI 缓存字幕" : `${tracks.length} 条轨道`}</span>
      </div>

      {aiProgress && (
        <div className="subtitle-ai-banner">
          <div className="subtitle-ai-row">
            <span>
              <LoaderCircle className="spin" size={12} />
              <span className="truncate">{aiProgress.message}</span>
            </span>
            <button type="button" className="hud-chip-btn" onClick={onCancelAi}>
              取消
            </button>
          </div>
          <div className="subtitle-ai-bar">
            <span style={{ width: `${Math.max(3, Math.min(100, aiProgress.percent))}%` }} />
          </div>
        </div>
      )}

      {!aiProgress && aiError && <div className="subtitle-ai-error">{aiError}</div>}

      <div className="episode-list subtitle-tracks">
        <button aria-current={!anySelected} onClick={() => onSelectTrack(-1)}>
          <span className="truncate">关闭字幕</span>
        </button>
        {tracks.map((track) => (
          <button key={track.id} aria-current={track.selected} onClick={() => onSelectTrack(track.id)}>
            <span className="truncate">{trackLabel(track, "字幕")}</span>
          </button>
        ))}
      </div>

      <div className="subtitle-adjust">
        <div className="subtitle-adjust-row">
          <span>时间偏移</span>
          <div className="subtitle-stepper">
            <button type="button" onClick={() => onDelay(clampSubDelay(subDelay - 0.5))}>
              −0.5s
            </button>
            <button
              type="button"
              className="subtitle-value"
              disabled={Math.abs(subDelay) < 0.05}
              title="恢复默认偏移 (0s)"
              onClick={() => onDelay(0)}
            >
              {formatSubDelay(subDelay)}
            </button>
            <button type="button" onClick={() => onDelay(clampSubDelay(subDelay + 0.5))}>
              +0.5s
            </button>
          </div>
        </div>
        <div className="subtitle-adjust-row">
          <span>字幕字号</span>
          <div className="subtitle-stepper">
            <button type="button" onClick={() => onScale(clampSubScale(subScale - 0.1))}>
              A−
            </button>
            <button
              type="button"
              className="subtitle-value"
              disabled={Math.abs(subScale - 1) < 0.01}
              title="恢复默认字号 (100%)"
              onClick={() => onScale(1)}
            >
              {formatSubScale(subScale)}
            </button>
            <button type="button" onClick={() => onScale(clampSubScale(subScale + 0.1))}>
              A+
            </button>
          </div>
        </div>
      </div>

      <div className="subtitle-actions">
        <button type="button" onClick={onOpenAi}>
          <Sparkles size={13} />
          {aiProgress ? "查看生成进度…" : cachedSrt ? "重新生成 AI 字幕…" : "生成 AI 字幕…"}
        </button>
        {cachedSrt && !aiProgress && (
          <button type="button" className="danger" title="删除已生成的缓存 AI 字幕" onClick={onDeleteAi}>
            <Trash2 size={13} />
            删除缓存
          </button>
        )}
      </div>
    </div>
  );
}

/** Playback speed selector popover above the HUD, matching EpisodePanel and SubtitlePanel. */
function SpeedPanel({
  speed,
  onSelect,
  onClose,
}: {
  speed: number;
  onSelect: (speed: number) => void;
  onClose: () => void;
}) {
  useTopmostEscape(true, onClose);
  const current = speed || 1;
  return (
    <div className="episode-panel speed-panel" role="dialog" aria-label="播放速度">
      <div className="episode-header">
        <strong>播放速度</strong>
        <span className="tabular">{formatSpeed(current)}</span>
      </div>
      <div className="episode-list">
        {SPEEDS.map((value) => (
          <button key={value} type="button" aria-current={Math.abs(current - value) < 0.01} onClick={() => onSelect(value)}>
            <span className="tabular">{value === 1 ? "正常速度" : formatSpeed(value)}</span>
          </button>
        ))}
      </div>
    </div>
  );
}

/** Transparent window that floats QuickTime-style controls over the native libmpv view. */
export function VideoOverlay() {
  const [current, setCurrent] = useState<MediaFile | null>(null);
  const currentId = useRef<string | null>(null);
  currentId.current = current?.id ?? null;
  const [allFiles, setAllFiles] = useState<MediaFile[]>([]);
  const allFilesRef = useRef<MediaFile[]>([]);
  allFilesRef.current = allFiles;
  const filesStale = useRef(false);
  const [playlist, setPlaylist] = useState<MediaFile[]>([]);
  const [status, setStatus] = useState<PlayerStatus>(EMPTY_STATUS);
  const previousVolume = useRef(100);
  const [interacting, setInteracting] = useState(false);
  const endedFile = useRef<string | null>(null);
  const [switching, setSwitching] = useState(false);
  const [visible, setVisible] = useState(true);
  const [aiOpen, setAiOpen] = useState(false);
  const [speedOpen, setSpeedOpen] = useState(false);
  const [subtitlesOpen, setSubtitlesOpen] = useState(false);
  const [episodesOpen, setEpisodesOpen] = useState(false);
  // The floating mini-player (a small window above other apps), as the native side reports it.
  const [floating, setFloating] = useState(false);
  // A speed changed from the keyboard shows briefly in the middle of the picture.
  const [speedFlash, setSpeedFlash] = useState<string | null>(null);
  const flashTimer = useRef<number>();
  // Quick presses step from the speed just asked for, before the player reports it.
  const pendingSpeed = useRef<{ speed: number; at: number } | null>(null);
  const currentSpeed = () => {
    const pending = pendingSpeed.current;
    return pending && Date.now() - pending.at < 1500 ? pending.speed : latest.current.status.speed;
  };
  const changeSpeed = (speed: number) => {
    pendingSpeed.current = { speed, at: Date.now() };
    void controlPlayer("speed", speed);
    setSpeedFlash(formatSpeed(speed));
    window.clearTimeout(flashTimer.current);
    flashTimer.current = window.setTimeout(() => setSpeedFlash(null), 900);
  };
  useEffect(() => onPlayerFloating(setFloating), []);
  const toggleFloating = () => void controlPlayer(floating ? "unfloat" : "float");
  const [cachedSrt, setCachedSrt] = useState<string | null>(null);
  const [aiJobs, setAiJobs] = useState<Record<string, SubtitleProgress>>({});
  const [aiErrors, setAiErrors] = useState<Record<string, string>>({});
  const [aiResults, setAiResults] = useState<Record<string, SubtitleResult>>({});
  const [error, setError] = useState<string | null>(null);
  const hideTimer = useRef<number>();
  const clickTimer = useRef<number>();
  const switchRequest = useRef(0);

  useEffect(() => {
    return onAiSubtitlesProgress((next) => {
      if (next.stage === "completed" || next.stage === "cancelled") {
        setAiJobs((prev) => {
          if (!prev[next.fileId]) return prev;
          const copy = { ...prev };
          delete copy[next.fileId];
          return copy;
        });
        if (next.stage === "completed" && currentId.current === next.fileId) {
          void getCachedAiSubtitles(next.fileId)
            .then((path) => {
              if (currentId.current === next.fileId) setCachedSrt(path);
            })
            .catch(() => undefined);
        }
        if (next.stage === "cancelled") {
          setAiErrors((prev) => {
            if (!prev[next.fileId]) return prev;
            const copy = { ...prev };
            delete copy[next.fileId];
            return copy;
          });
        }
      } else {
        setAiJobs((prev) => ({ ...prev, [next.fileId]: next }));
      }
    });
  }, []);

  const startAi = async (fileId: string, config: AiSubtitleConfig) => {
    setAiErrors((prev) => {
      const copy = { ...prev };
      delete copy[fileId];
      return copy;
    });
    setAiResults((prev) => {
      const copy = { ...prev };
      delete copy[fileId];
      return copy;
    });
    setAiJobs((prev) => ({
      ...prev,
      [fileId]: { fileId, stage: "starting", percent: 3, message: "正在准备音频…" },
    }));
    try {
      const result = await generateAiSubtitles(fileId, config);
      setAiJobs((prev) => {
        const copy = { ...prev };
        delete copy[fileId];
        return copy;
      });
      setAiResults((prev) => ({ ...prev, [fileId]: result }));
      if (currentId.current === fileId) setCachedSrt(result.srtPath);
    } catch (cause) {
      const message = cause instanceof Error ? cause.message : String(cause);
      setAiJobs((prev) => {
        const copy = { ...prev };
        delete copy[fileId];
        return copy;
      });
      if (message !== "已取消生成字幕") {
        setAiErrors((prev) => ({ ...prev, [fileId]: message }));
        throw cause;
      }
    }
  };

  const cancelAi = async (fileId: string) => {
    await cancelAiSubtitles(fileId);
    setAiJobs((prev) => {
      if (!prev[fileId]) return prev;
      const copy = { ...prev };
      delete copy[fileId];
      return copy;
    });
  };

  const deleteAi = async (fileId: string) => {
    await deleteAiSubtitles(fileId);
    setAiResults((prev) => {
      const copy = { ...prev };
      delete copy[fileId];
      return copy;
    });
    setAiErrors((prev) => {
      const copy = { ...prev };
      delete copy[fileId];
      return copy;
    });
    if (currentId.current === fileId) setCachedSrt(null);
  };

  useEffect(() => {
    previousVolume.current = unmuteVolume(previousVolume.current, status);
  }, [status.fileId, status.volume]);
  useEffect(() => () => window.clearTimeout(clickTimer.current), []);

  // Follow the player; only resolve file details when the file changes.
  useEffect(() => {
    let resolvedId: string | null = null;
    let pending = false;
    let disposed = false;
    const resolve = (next: PlayerStatus) => {
      if (disposed) return;
      setStatus(next);
      const id = next.fileId ?? null;
      if (!id) {
        resolvedId = null;
        setCurrent(null);
        setError(null);
        return;
      }
      if (resolvedId === id || pending) return;
      pending = true;
      void getCurrentPlayerFile()
        .then((file) => {
          if (!disposed && file?.id === id) {
            resolvedId = id;
            // Songs belong to the library window; this one only follows videos.
            setCurrent(file.mediaKind === "music" ? null : file);
            setError(null);
          }
        })
        .catch((cause) => {
          if (!disposed) setError(String(cause));
        })
        .finally(() => {
          pending = false;
        });
    };
    const off = subscribePlayer(resolve);
    const recover = () => void getPlayerStatus().then(resolve).catch(() => undefined);
    window.addEventListener("focus", recover);
    recover();
    return () => {
      disposed = true;
      off();
      window.removeEventListener("focus", recover);
    };
  }, []);

  useEffect(() => {
    let disposed = false;
    const reload = () => {
      if (!currentId.current) {
        filesStale.current = true;
        return;
      }
      filesStale.current = false;
      void listMediaFiles()
        .then((next) => {
          if (!disposed) setAllFiles(next);
        })
        .catch(() => undefined);
    };
    const offScan = onSourceScan((event) => {
      if (event.phase === "finished") reload();
    });
    const offSync = onSyncApplied(reload);
    return () => {
      disposed = true;
      offScan();
      offSync();
    };
  }, []);

  useEffect(() => {
    if (!current) return;
    if (filesStale.current || allFilesRef.current.length === 0 || !allFilesRef.current.some((file) => file.id === current.id)) {
      filesStale.current = false;
      void listMediaFiles().then(setAllFiles).catch(() => undefined);
    }
    void getPlayerPlaylist().then(setPlaylist).catch(() => undefined);
    const id = current.id;
    setCachedSrt(null);
    void getCachedAiSubtitles(id)
      .then((path) => {
        if (currentId.current === id) setCachedSrt(path);
      })
      .catch(() => undefined);
    void getAiSubtitleStatus(id)
      .then((progress) => {
        if (progress && progress.stage !== "completed" && progress.stage !== "cancelled") {
          setAiJobs((prev) => ({ ...prev, [id]: progress }));
        }
      })
      .catch(() => undefined);
  }, [current?.id]);

  const movieWorks = useMemo(
    () => buildMovieWorks(allFiles.filter((file) => file.mediaKind === "movie")),
    [allFiles],
  );

  // Folder playlists win when playing from Files; otherwise the series the file belongs to.
  const { queue, work } = useMemo(
    () =>
      current
        ? videoQueue(current, [], playlist, movieWorks)
        : { queue: [] as MediaFile[], work: null },
    [current, movieWorks, playlist],
  );

  // The library's name for the work (TMDB title and edition), looked up as its poster does.
  const [metadata, setMetadata] = useState<{ workId: string; value: MovieMetadata } | null>(null);
  const lookup = work && { work, workId: work.id, fileId: work.files[0].id, name: lookupNameOf(work), series: work.isSeries };
  useEffect(() => {
    if (!lookup) return;
    let cancelled = false;
    getMovieMetadata(lookup.work)
      .then((value) => {
        if (!cancelled) setMetadata({ workId: lookup.workId, value });
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
    // The work's identity, not the object, decides when to look up again.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [lookup?.workId, lookup?.fileId, lookup?.name, lookup?.series]);

  const seasons = useMemo(() => [...new Set(queue.map(seasonOf))].sort(compareSeasons), [queue]);
  const index = queue.findIndex((file) => file.id === current?.id);
  const isSeries = !!work?.isSeries;
  const title =
    (work && displayTitleOf(work, metadata?.workId === work.id ? metadata.value : undefined)) ||
    (current ? cleanWorkTitle(current.displayName) || current.displayName : "");
  const subtitle =
    current && isSeries
      ? `${seasons.length > 1 ? `${seasonLabel(seasonOf(current))} · ` : ""}${episodeLabel(current, Math.max(index, 0))}`
      : "";

  useEffect(() => {
    if (current) void setNowPlayingInfo({ fileId: current.id, title, album: subtitle }).catch(() => undefined);
  }, [current?.id, title, subtitle]);

  // Controls stay visible while paused, at the end, or while being used.
  useEffect(() => {
    const reveal = () => {
      setVisible(true);
      window.clearTimeout(hideTimer.current);
      if (!aiOpen && !speedOpen && !episodesOpen && !subtitlesOpen && !status.paused && !status.eofReached && !interacting) {
        hideTimer.current = window.setTimeout(() => setVisible(false), 3000);
      }
    };
    reveal();
    window.addEventListener("mousemove", reveal);
    window.addEventListener("pointerdown", reveal);
    window.addEventListener("keydown", reveal);
    return () => {
      window.removeEventListener("mousemove", reveal);
      window.removeEventListener("pointerdown", reveal);
      window.removeEventListener("keydown", reveal);
      window.clearTimeout(hideTimer.current);
    };
  }, [aiOpen, speedOpen, episodesOpen, subtitlesOpen, status.paused, status.eofReached, interacting]);

  const switchEpisode = async (file: MediaFile) => {
    if (switching) return;
    setSwitching(true);
    const request = ++switchRequest.current;
    setError(null);
    try {
      await openNativePlayer(file.id, true);
      const next = await getPlayerStatus();
      if (request === switchRequest.current && next.fileId === file.id) {
        setCurrent(file);
        setStatus(next);
      }
    } catch (cause) {
      if (request !== switchRequest.current || isOpenCancelled(cause)) return;
      // When nothing plays any more the library window takes over and reports the failure.
      const now = await getPlayerStatus().catch(() => EMPTY_STATUS);
      if (request === switchRequest.current && now.fileId) setError(String(cause));
    } finally {
      if (request === switchRequest.current) setSwitching(false);
    }
  };

  const latest = useRef({ status, index, queue, switching, current });
  latest.current = { status, index, queue, switching, current };

  const step = (direction: -1 | 1) => {
    const { index: position, queue: items, switching: busy } = latest.current;
    const target = items[position + direction];
    if (!busy && position >= 0 && target) void switchEpisode(target);
  };
  const volume = (value: number) => void controlPlayer("volume", Math.max(0, Math.min(100, Math.round(value))));
  const toggleMute = () => volume(latest.current.status.volume > 0 ? 0 : previousVolume.current);
  const togglePlay = () => {
    const { status: now, current: file } = latest.current;
    if (now.eofReached && file) void switchEpisode(file);
    else void controlPlayer("play_pause");
  };

  // Next episode when a video ends.
  useEffect(() => {
    if (!status.eofReached) {
      endedFile.current = null;
      return;
    }
    if (queue.length > 1 && current && status.fileId === current.id && endedFile.current !== current.id && !switching) {
      endedFile.current = current.id;
      const position = queue.findIndex((file) => file.id === current.id);
      if (position >= 0 && position < queue.length - 1) void switchEpisode(queue[position + 1]);
    }
  }, [status.eofReached, queue, current?.id]);

  // Keyboard: the same keys as QuickTime and IINA.
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        if (isModalOpen()) return;
        event.preventDefault();
        void controlPlayer("exit_fullscreen");
        return;
      }
      // ⌘W (Ctrl+W) leaves the video like the red button; this borderless window cannot close itself.
      if (onlyPrimaryKey(event) && event.key.toLowerCase() === "w") {
        event.preventDefault();
        void controlPlayer("stop");
        return;
      }
      if (aiOpen || event.metaKey || event.ctrlKey || event.altKey || isEditableTarget(event.target)) return;
      // Sliders and pop-ups handle their own arrow keys.
      if (event.target instanceof HTMLInputElement || event.target instanceof HTMLSelectElement) return;
      const actions: Record<string, () => void> = {
        Space: togglePlay,
        KeyK: togglePlay,
        ArrowLeft: () => void controlPlayer("seek", -5),
        ArrowRight: () => void controlPlayer("seek", 5),
        KeyJ: () => void controlPlayer("seek", -10),
        KeyL: () => void controlPlayer("seek", 10),
        ArrowUp: () => volume(latest.current.status.volume + 5),
        ArrowDown: () => volume(latest.current.status.volume - 5),
        KeyM: toggleMute,
        KeyF: () => void controlPlayer("fullscreen"),
        KeyP: () => void controlPlayer("float"),
        BracketLeft: () => changeSpeed(stepSpeed(currentSpeed(), -1)),
        BracketRight: () => changeSpeed(stepSpeed(currentSpeed(), 1)),
        Backslash: () => changeSpeed(1),
      };
      const action = actions[event.code];
      if (!action) return;
      if (event.target instanceof HTMLButtonElement && event.code === "Space") return;
      event.preventDefault();
      action();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [aiOpen]);

  // Menu bar and media keys.
  useEffect(
    () =>
      onMenuAction((id) => {
        if (!latest.current.current) return;
        if (id === "cove.play-pause") togglePlay();
        else if (id === "cove.next") step(1);
        else if (id === "cove.previous") step(-1);
        else if (id === "cove.volume-up") volume(latest.current.status.volume + 10);
        else if (id === "cove.volume-down") volume(latest.current.status.volume - 10);
        else if (id === "cove.stop") void controlPlayer("stop");
      }),
    [],
  );

  if (!current) {
    return (
      <main className="video-overlay visible loading">
        <div className="video-status">
          {error ? (
            <p>{error}</p>
          ) : (
            <>
              <LoaderCircle className="spin" size={22} />
              <p>正在准备播放…</p>
            </>
          )}
          <button className="hud-text-button" title={`停止播放 (${shortcutLabel("⌘.")})`} onClick={() => void controlPlayer("stop")}>
            停止
          </button>
        </div>
      </main>
    );
  }

  const audioTracks = status.tracks.filter((track) => track.kind === "audio");
  const subtitleTracks = status.tracks.filter((track) => track.kind === "sub");
  const currentAiJob = aiJobs[current.id] ?? null;
  const currentAiError = aiErrors[current.id] ?? null;
  const currentAiResult = aiResults[current.id] ?? null;
  const VolumeIcon = status.volume === 0 ? VolumeX : status.volume < 50 ? Volume1 : Volume2;
  const shownError = error || status.error;

  const episodeItem = (file: MediaFile, position: number): MenuEntry => ({
    label: isSeries && (episodeOf(file) ?? 0) > 0 ? episodeLabel(file, position) : cleanWorkTitle(file.displayName) || file.displayName,
    checked: file.id === current.id,
    action: () => void switchEpisode(file),
  });

  /** Everything beyond play/pause lives in a native right-click menu, as in IINA and QuickTime. */
  const videoMenu = (event: React.MouseEvent) => {
    const episodes: MenuEntry[] =
      seasons.length > 1
        ? seasons.map((season) => ({
            label: seasonLabel(season),
            submenu: queue.filter((file) => seasonOf(file) === season).map(episodeItem),
          }))
        : queue.map(episodeItem);
    void showContextMenu(event, [
      { label: status.paused || status.eofReached ? "播放" : "暂停", action: togglePlay },
      "separator",
      ...(queue.length > 1 ? [{ label: isSeries ? "选集" : "同一文件夹", submenu: episodes }] : []),
      {
        label: "播放速度",
        submenu: SPEEDS.map((speed) => ({
          label: speed === 1 ? "正常速度" : formatSpeed(speed),
          checked: Math.abs(status.speed - speed) < 0.01,
          action: () => changeSpeed(speed),
        })),
      },
      ...(audioTracks.length > 1
        ? [
            {
              label: "音轨",
              submenu: audioTracks.map((track) => ({
                label: trackLabel(track, "音轨"),
                checked: track.selected,
                action: () => void controlPlayer("audio", track.id),
              })),
            },
          ]
        : []),
      {
        label: "字幕",
        submenu: [
          { label: "关闭", checked: !subtitleTracks.some((track) => track.selected), action: () => void controlPlayer("subtitle", -1) },
          ...subtitleTracks.map((track) => ({
            label: trackLabel(track, "字幕"),
            checked: track.selected,
            action: () => void controlPlayer("subtitle", track.id),
          })),
          "separator",
          {
            label: "字幕偏移与字号…",
            action: () => {
              setSpeedOpen(false);
              setEpisodesOpen(false);
              setSubtitlesOpen(true);
            },
          },
          ...(currentAiJob
            ? [
                { label: `查看 AI 字幕进度（${currentAiJob.percent}%）…`, action: () => setAiOpen(true) },
                { label: "取消生成 AI 字幕", action: () => void cancelAi(current.id) },
              ]
            : [
                { label: cachedSrt ? "重新生成 AI 字幕…" : "生成 AI 字幕…", action: () => setAiOpen(true) },
                ...(cachedSrt ? [{ label: "删除缓存 AI 字幕", action: () => void deleteAi(current.id) }] : []),
              ]),
        ],
      },
      "separator",
      { label: floating ? "恢复窗口" : "小窗播放", action: toggleFloating },
      { label: "全屏", action: () => void controlPlayer("fullscreen") },
      { label: "停止播放", action: () => void controlPlayer("stop") },
    ]);
  };

  return (
    <main className={`video-overlay ${visible ? "visible" : "idle"}`} onContextMenu={videoMenu}>
      <div
        className="video-surface"
        aria-hidden="true"
        onClick={(event) => {
          // The first click outside an open HUD popover only closes it.
          if (episodesOpen || subtitlesOpen || speedOpen) {
            setEpisodesOpen(false);
            setSubtitlesOpen(false);
            setSpeedOpen(false);
            return;
          }
          if (event.detail === 1) {
            window.clearTimeout(clickTimer.current);
            clickTimer.current = window.setTimeout(togglePlay, 240);
          }
        }}
        onDoubleClick={() => {
          window.clearTimeout(clickTimer.current);
          void controlPlayer("fullscreen");
        }}
      />

      {isWindows && (
        <div
          className="video-winbar"
          onMouseDown={(event) => {
            if (event.button !== 0 || (event.target as Element).closest("button")) return;
            if (event.detail === 2) void controlPlayer("fullscreen");
            else void controlPlayer("drag_window");
          }}
          onPointerEnter={() => setInteracting(true)}
          onPointerLeave={() => setInteracting(false)}
        >
          <button
            type="button"
            className="video-back-btn"
            title="返回资料库 (Esc)"
            aria-label="返回资料库"
            onClick={() => void controlPlayer("stop")}
          >
            <ChevronLeft size={16} />
            {!floating && <span>返回</span>}
          </button>
          <WindowControls
            variant="video"
            compact={floating}
            onMinimize={() => void controlPlayer("minimize_window")}
            onToggleMaximize={() => void controlPlayer("toggle_maximize_window")}
            onClose={() => void controlPlayer("stop")}
          />
        </div>
      )}

      <div className="video-title">
        <strong>{title}</strong>
        {subtitle && <span>{subtitle}</span>}
      </div>

      {speedFlash && (
        <div className="speed-flash" aria-live="polite">
          {speedFlash}
        </div>
      )}

      {shownError && (
        <div className="video-error" role="alert">
          {shownError}
        </div>
      )}

      <section
        className="video-hud"
        onPointerEnter={() => setInteracting(true)}
        onPointerLeave={() => setInteracting(false)}
        onFocusCapture={() => setInteracting(true)}
        onBlurCapture={(event) => {
          if (!event.currentTarget.contains(event.relatedTarget)) setInteracting(false);
        }}
      >
        <div className="hud-row">
          <div className="hud-group">
            <button className="hud-icon" title={status.volume > 0 ? "静音 (M)" : "取消静音 (M)"} onClick={toggleMute}>
              <VolumeIcon size={17} />
            </button>
            <Slider className="hud-volume" ariaLabel="音量" min={0} max={100} value={status.volume} onCommit={volume} />
          </div>
          <div className="hud-group center">
            <button className="hud-icon" title="后退 10 秒 (J)" aria-label="后退 10 秒" onClick={() => void controlPlayer("seek", -10)}>
              <SkipIcon />
            </button>
            <button
              className="hud-icon play"
              title={status.paused || status.eofReached ? "播放 (空格)" : "暂停 (空格)"}
              disabled={switching}
              onClick={togglePlay}
            >
              {switching ? (
                <LoaderCircle className="spin" size={22} />
              ) : status.paused || status.eofReached ? (
                <Play size={24} fill="currentColor" strokeWidth={0} />
              ) : (
                <Pause size={24} fill="currentColor" strokeWidth={0} />
              )}
            </button>
            <button className="hud-icon" title="前进 10 秒 (L)" aria-label="前进 10 秒" onClick={() => void controlPlayer("seek", 10)}>
              <SkipIcon forward />
            </button>
          </div>
          <div className="hud-group end">
            <button
              className={`hud-text-button speed ${speedOpen || Math.abs(status.speed - 1) > 0.01 ? "active" : ""}`}
              aria-expanded={speedOpen}
              title="播放速度（[ 减慢，] 加快，\ 恢复）"
              aria-label={`播放速度 ${formatSpeed(status.speed)}`}
              onClick={() => {
                setEpisodesOpen(false);
                setSubtitlesOpen(false);
                setSpeedOpen((open) => !open);
              }}
            >
              {formatSpeed(status.speed || 1)}
            </button>
            <button
              className={`hud-text-button ${subtitlesOpen || currentAiJob || subtitleTracks.some((track) => track.selected) ? "active" : ""}`}
              aria-expanded={subtitlesOpen}
              aria-label={currentAiJob ? `字幕生成中 ${currentAiJob.percent}%` : "字幕设置"}
              title={currentAiJob ? `${currentAiJob.message}（${currentAiJob.percent}%）` : "字幕轨道、偏移、大小与 AI 字幕"}
              onClick={() => {
                setSpeedOpen(false);
                setEpisodesOpen(false);
                setSubtitlesOpen((open) => !open);
              }}
            >
              {currentAiJob ? <LoaderCircle className="spin" size={15} /> : <Captions size={16} />}
              <span className="hud-text-label tabular">{currentAiJob ? `${currentAiJob.percent}%` : "字幕"}</span>
            </button>
            {queue.length > 1 && (
              <button
                className={`hud-text-button ${episodesOpen ? "active" : ""}`}
                aria-expanded={episodesOpen}
                title={isSeries ? "选集" : "同一文件夹中的视频"}
                onClick={() => {
                  setSpeedOpen(false);
                  setSubtitlesOpen(false);
                  setEpisodesOpen((open) => !open);
                }}
              >
                <ListVideo size={16} />
                <span className="hud-text-label">{isSeries ? "选集" : "列表"}</span>
              </button>
            )}
            <button
              className={`hud-icon ${floating ? "active" : ""}`}
              title={floating ? "恢复窗口 (P)" : "小窗播放 (P)"}
              aria-label={floating ? "恢复窗口" : "小窗播放"}
              aria-pressed={floating}
              onClick={toggleFloating}
            >
              <PictureInPicture2 size={17} />
            </button>
          </div>
        </div>
        <div className="hud-progress">
          <span className="tabular">{formatClock(status.position)}</span>
          <Slider
            ariaLabel="播放进度"
            min={0}
            max={Math.max(status.duration, 1)}
            value={status.position}
            disabled={status.duration <= 0 || switching}
            onCommit={(value) => void controlPlayer("seek_absolute", value)}
          />
          <span className="tabular">-{formatClock(Math.max(0, status.duration - status.position))}</span>
        </div>
      </section>

      {speedOpen && (
        <SpeedPanel
          speed={status.speed}
          onClose={() => setSpeedOpen(false)}
          onSelect={(speed) => {
            changeSpeed(speed);
            setSpeedOpen(false);
          }}
        />
      )}

      {episodesOpen && queue.length > 1 && (
        <EpisodePanel
          queue={queue}
          current={current}
          isSeries={isSeries}
          switching={switching}
          onClose={() => setEpisodesOpen(false)}
          onPick={(file) => {
            setEpisodesOpen(false);
            void switchEpisode(file);
          }}
        />
      )}

      {subtitlesOpen && (
        <SubtitlePanel
          tracks={subtitleTracks}
          subDelay={status.subDelay ?? 0}
          subScale={status.subScale ?? 1}
          cachedSrt={cachedSrt}
          aiProgress={currentAiJob}
          aiError={currentAiError}
          onSelectTrack={(trackId) => void controlPlayer("subtitle", trackId)}
          onDelay={(seconds) => void controlPlayer("sub_delay", seconds)}
          onScale={(scale) => void controlPlayer("sub_scale", scale)}
          onOpenAi={() => {
            setSubtitlesOpen(false);
            setAiOpen(true);
          }}
          onCancelAi={() => void cancelAi(current.id)}
          onDeleteAi={() => void deleteAi(current.id)}
          onClose={() => setSubtitlesOpen(false)}
        />
      )}

      {aiOpen && (
        <AiSubtitlesSheet
          file={current}
          cached={!!cachedSrt}
          activeProgress={currentAiJob}
          jobError={currentAiError}
          jobResult={currentAiResult}
          onClose={() => setAiOpen(false)}
          onStart={startAi}
          onCancel={cancelAi}
          onDelete={deleteAi}
        />
      )}
      <MenuHost />
    </main>
  );
}
