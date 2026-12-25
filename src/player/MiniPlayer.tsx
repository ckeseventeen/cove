import {
  ListMusic,
  LoaderCircle,
  Maximize2,
  MessageSquareQuote,
  Minimize2,
  Music2,
  Pause,
  Play,
  Repeat,
  Repeat1,
  Shuffle,
  SkipBack,
  SkipForward,
  Volume1,
  Volume2,
  VolumeX,
} from "lucide-react";
import { songParts } from "../lib/media";
import { formatClock } from "../lib/format";
import { Slider } from "../ui/controls";
import { usePlayer } from "./PlayerProvider";
import { usePlayerStatus } from "./statusStore";

export function Artwork({ url, size, className = "" }: { url?: string; size: number; className?: string }) {
  return (
    <span className={`artwork ${className}`} style={{ width: size, height: size }}>
      {url ? <img src={url} alt="" draggable={false} /> : <Music2 size={Math.round(size * 0.42)} strokeWidth={1.6} />}
    </span>
  );
}

export function PlayPauseButton({ size = 18, className = "" }: { size?: number; className?: string }) {
  const player = usePlayer();
  const id = player.nowPlaying?.id;
  const showPlay = usePlayerStatus((status) => status.fileId !== id || status.paused || status.eofReached);
  const music = !!player.nowPlaying && !player.isVideo;
  return (
    <button
      className={`icon-btn transport-play ${className}`}
      disabled={!music || !!player.openingId}
      aria-label={showPlay ? "播放" : "暂停"}
      title={showPlay ? "播放" : "暂停"}
      onClick={player.togglePlay}
    >
      {player.openingId && music ? (
        <LoaderCircle className="spin" size={size} />
      ) : showPlay ? (
        <Play size={size} fill="currentColor" strokeWidth={0} />
      ) : (
        <Pause size={size} fill="currentColor" strokeWidth={0} />
      )}
    </button>
  );
}

export function ShuffleButton({ size = 15 }: { size?: number }) {
  const player = usePlayer();
  return (
    <button
      className="icon-btn"
      aria-pressed={player.shuffle}
      disabled={!player.nowPlaying || player.isVideo || player.queue.length < 2}
      title={player.shuffle ? "关闭随机播放" : "随机播放"}
      onClick={player.toggleShuffle}
    >
      <Shuffle size={size} />
    </button>
  );
}

export function RepeatButton({ size = 15 }: { size?: number }) {
  const player = usePlayer();
  const label = player.repeat === "off" ? "重复：关闭" : player.repeat === "all" ? "重复：全部" : "重复：单曲";
  return (
    <button
      className="icon-btn"
      aria-pressed={player.repeat !== "off"}
      disabled={!player.nowPlaying || player.isVideo}
      title={label}
      aria-label={label}
      onClick={player.cycleRepeat}
    >
      {player.repeat === "one" ? <Repeat1 size={size} /> : <Repeat size={size} />}
    </button>
  );
}

export function TransportButtons({ size = 16, extended = true }: { size?: number; extended?: boolean }) {
  const player = usePlayer();
  const music = !!player.nowPlaying && !player.isVideo;
  const canNext = music && player.currentIndex >= 0 && (player.currentIndex < player.queue.length - 1 || player.repeat === "all");
  return (
    <div className="transport">
      {extended && <ShuffleButton />}
      <button className="icon-btn" disabled={!music || !!player.openingId} title="上一首" aria-label="上一首" onClick={player.previous}>
        <SkipBack size={size} fill="currentColor" strokeWidth={0} />
      </button>
      <PlayPauseButton size={size + 2} />
      <button className="icon-btn" disabled={!canNext || !!player.openingId} title="下一首" aria-label="下一首" onClick={player.next}>
        <SkipForward size={size} fill="currentColor" strokeWidth={0} />
      </button>
      {extended && <RepeatButton />}
    </div>
  );
}

export function ProgressBar({ className = "" }: { className?: string }) {
  const player = usePlayer();
  const id = player.nowPlaying?.id;
  const live = usePlayerStatus((status) => status.fileId === id && !!id);
  const livePosition = usePlayerStatus((status) => (status.fileId === id ? Math.floor(status.position) : 0));
  const liveDuration = usePlayerStatus((status) => (status.fileId === id ? Math.floor(status.duration) : 0));
  // A song restored from the last session shows where it will resume.
  const position = live ? livePosition : Math.floor(player.resumeAt?.position ?? 0);
  const duration = live ? liveDuration : Math.floor(player.resumeAt?.duration ?? 0);
  return (
    <div className={`progress-row ${className}`}>
      <span className="time tabular">{formatClock(position)}</span>
      <Slider
        className="thin"
        ariaLabel="播放进度"
        min={0}
        max={Math.max(duration, 1)}
        value={position}
        valueText={`${formatClock(position)} / ${formatClock(duration)}`}
        disabled={!live || duration <= 0 || !!player.openingId}
        onCommit={player.seek}
      />
      <span className="time tabular">-{formatClock(Math.max(0, duration - position))}</span>
    </div>
  );
}

export function VolumeControl({ slider = true }: { slider?: boolean }) {
  const player = usePlayer();
  const volume = usePlayerStatus((status) => Math.round(status.volume));
  const Icon = volume === 0 ? VolumeX : volume < 50 ? Volume1 : Volume2;
  return (
    <div className="volume">
      <button className="icon-btn" title={volume > 0 ? "静音" : "取消静音"} aria-label={volume > 0 ? "静音" : "取消静音"} onClick={player.toggleMute}>
        <Icon size={16} />
      </button>
      {slider && <Slider className="volume-slider" ariaLabel="音量" min={0} max={100} value={volume} onCommit={player.setVolume} />}
    </div>
  );
}

/** Floating bottom glass music dock: shown while a song plays, over both library and Now Playing. */
export function MusicDock() {
  const player = usePlayer();
  const file = player.nowPlaying && !player.isVideo ? player.nowPlaying : null;
  if (!file) return null;
  const fallback = songParts(file);
  const title = player.metadata?.title || fallback.title;
  const artist = player.metadata?.artist || fallback.artist;
  const album = player.metadata?.album || "";
  const failed = !!player.error && !player.openingId;
  return (
    <div className="music-dock" role="region" aria-label="音乐播放控制">
      <div className="dock-track">
        <button
          className="dock-art"
          title={player.fullScreen ? "返回资料库" : "显示正在播放"}
          aria-label={player.fullScreen ? "返回资料库" : "显示正在播放"}
          aria-pressed={player.fullScreen}
          onClick={() => player.setFullScreen(!player.fullScreen)}
        >
          <Artwork url={player.metadata?.artworkUrl} size={46} />
          <span className="dock-art-overlay" aria-hidden="true">
            {player.fullScreen ? <Minimize2 size={15} /> : <Maximize2 size={15} />}
          </span>
        </button>
        <div className="dock-meta">
          <button
            className="dock-title truncate"
            title={title}
            onClick={() => player.setFullScreen(!player.fullScreen)}
          >
            {title}
          </button>
          <div className={`dock-subtitle truncate ${failed ? "error" : ""}`}>
            {failed ? player.error : [artist || "未知艺人", album].filter(Boolean).join(" · ")}
          </div>
        </div>
      </div>

      <div className="dock-center">
        <TransportButtons size={16} extended />
        <ProgressBar className="dock-progress" />
      </div>

      <div className="dock-tools">
        <VolumeControl />
        <button
          className="icon-btn"
          aria-pressed={player.panel === "lyrics"}
          title="歌词"
          aria-label="歌词"
          onClick={() => player.togglePanel("lyrics")}
        >
          <MessageSquareQuote size={16} />
        </button>
        <button
          className="icon-btn"
          aria-pressed={player.panel === "queue"}
          title="待播清单"
          aria-label="待播清单"
          onClick={() => player.togglePanel("queue")}
        >
          <ListMusic size={17} />
        </button>
      </div>
    </div>
  );
}
