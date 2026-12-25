import { useEffect, useMemo, useRef, useState } from "react";
import { Check, Film, LoaderCircle, Play, Star } from "lucide-react";
import type { Route } from "../app/navigation";
import type { Library } from "../app/useLibrary";
import { plural } from "../lib/format";
import {
  categoryOf,
  containingFolder,
  displayTitleOf,
  progressLabel,
  uniqueEpisodes,
  versionCountOf,
  workProgress,
  type MediaWork,
  type WorkProgress,
} from "../lib/media";
import { compareWorks, needsAllDetails, type MovieSort } from "../lib/movieLookup";
import { offlineActions } from "../lib/offline";
import { showContextMenu } from "../lib/native";
import { getMovieMetadata, type MovieMetadata } from "../lib/nimbus";
import { usePlayer } from "../player/PlayerProvider";
import { EmptyState, Popup, Segmented, useIncrementalCount } from "../ui/controls";

export type MovieCategory = "all" | "movie" | "tv" | "documentary" | "animation";

function useStoredState<T extends string>(key: string, allowed: readonly T[], fallback: T) {
  const [value, setValue] = useState<T>(() => {
    try {
      const saved = localStorage.getItem(key) as T | null;
      return saved && allowed.includes(saved) ? saved : fallback;
    } catch {
      return fallback;
    }
  });
  const update = (next: T) => {
    setValue(next);
    try {
      localStorage.setItem(key, next);
    } catch {
      // Preferences are best effort.
    }
  };
  return [value, update] as const;
}

type Props = {
  library: Library;
  sourceId?: string;
  onOpenWork: (work: MediaWork) => void;
  onNavigate: (route: Route) => void;
};

export function MoviesView({ library, sourceId, onOpenWork, onNavigate }: Props) {
  const [category, setCategory] = useStoredState<MovieCategory>("cove-movie-category", ["all", "movie", "tv", "documentary", "animation"], "all");
  const [sort, setSort] = useStoredState<MovieSort>("cove-movie-sort", ["title", "recent", "oldest", "rating"], "title");
  const source = library.sources.find((item) => item.id === sourceId);
  const { movieMetadata } = library;

  const scoped = useMemo(
    () =>
      sourceId
        ? library.works.filter((work) => work.files.some((file) => file.sourceIds?.includes(sourceId) || file.sourceId === sourceId))
        : library.works,
    [library.works, sourceId],
  );

  const loading = useAllDetails(scoped, library, needsAllDetails(category, sort));
  const shown = useMemo(
    () =>
      scoped
        .filter((work) => category === "all" || categoryOf(work, movieMetadata[work.id]) === category)
        .sort(compareWorks(sort, movieMetadata)),
    [category, movieMetadata, scoped, sort],
  );

  const { count, sentinel } = useIncrementalCount(shown.length, 60, `${category}|${sort}|${sourceId}`);
  const filtered = category !== "all";

  return (
    <div className="page">
      <header className="page-header">
        <div className="heading">
          <h1 className="large-title">{source?.label ?? "影视"}</h1>
          <p className="page-subtitle">
            {plural(shown.length, "部作品")}
            {loading && " · 正在载入作品资料…"}
            {source && (
              <>
                {" · "}
                <button className="btn plain inline" onClick={() => onNavigate({ name: "movies" })}>
                  显示全部影视
                </button>
              </>
            )}
          </p>
        </div>
      </header>
      <div className="filter-bar">
        <Segmented<MovieCategory>
          ariaLabel="类别"
          value={category}
          onChange={setCategory}
          options={[
            { value: "all", label: "全部" },
            { value: "movie", label: "电影" },
            { value: "tv", label: "剧集" },
            { value: "documentary", label: "纪录片" },
            { value: "animation", label: "动画" },
          ]}
        />
        <div className="group">
          <Popup<MovieSort>
            ariaLabel="排序方式"
            value={sort}
            onChange={setSort}
            options={[
              { value: "title", label: "按片名" },
              { value: "recent", label: "按年份（新→旧）" },
              { value: "oldest", label: "按年份（旧→新）" },
              { value: "rating", label: "按评分" },
            ]}
          />
        </div>
      </div>

      {shown.length ? (
        <div className="poster-grid">
          {shown.slice(0, count).map((work) => (
            <MovieCard
              key={work.id}
              work={work}
              metadata={movieMetadata[work.id]}
              onMetadata={(metadata) => library.setMovieMetadata(work.id, metadata)}
              onOpen={() => onOpenWork(work)}
              onNavigate={onNavigate}
              progress={workProgress(work, library.savedById)}
              onMark={library.markWatched}
              offlineMenu={
                !work.isSeries && !["local", "smb"].includes(library.accounts.find((account) => account.id === work.files[0].accountId)?.provider ?? "local")
                  ? offlineActions([work.files[0].id], library.offline, { download: "下载以离线观看", remove: "移除下载" }).map((action) => ({
                      label: action.label,
                      action: () =>
                        action.kind === "download" ? void library.download(action.ids) : action.kind === "cancel" ? library.cancelDownload(action.ids) : library.removeDownload(action.ids),
                    }))
                  : []
              }
            />
          ))}
          <div ref={sentinel} className="sentinel" />
        </div>
      ) : (
        <EmptyState
          icon={<Film size={44} strokeWidth={1.3} />}
          title={loading ? "正在载入作品资料…" : filtered ? "没有符合条件的作品" : "影视资料库是空的"}
          message={
            loading
              ? undefined
              : filtered
                ? "这个类别下暂时没有作品。"
                : "在左侧“位置”中打开存放影片的文件夹，选择“添加到资料库”，Cove 会整理其中的电影和剧集。"
          }
        >
          {filtered ? (
            <button className="btn" onClick={() => setCategory("all")}>
              显示全部
            </button>
          ) : (
            <button className="btn" onClick={() => onNavigate({ name: "storage", accountId: "local", path: "/" })}>
              打开本地磁盘
            </button>
          )}
        </EmptyState>
      )}
    </div>
  );
}

/**
 * Fetch the details a filter or an order needs for every work, not only for the posters scrolled into
 * view. Each work is asked once while the page is open (cached details come back at once) and these
 * prefetches wait behind the posters on screen. Returns whether any are still on their way.
 */
function useAllDetails(works: MediaWork[], library: Library, enabled: boolean) {
  const [waiting, setWaiting] = useState(0);
  const requested = useRef(new Set<string>());
  const known = useRef(library.movieMetadata);
  known.current = library.movieMetadata;
  const { setMovieMetadata } = library;
  useEffect(() => {
    if (!enabled) return;
    const missing = works.filter((work) => !known.current[work.id] && !requested.current.has(work.id));
    if (!missing.length) return;
    setWaiting((count) => count + missing.length);
    for (const work of missing) {
      requested.current.add(work.id);
      getMovieMetadata(work, { background: true })
        .then((metadata) => setMovieMetadata(work.id, metadata))
        .catch(() => undefined)
        .finally(() => setWaiting((count) => count - 1));
    }
  }, [enabled, works, setMovieMetadata]);
  return enabled && waiting > 0;
}

export function workSubtitle(work: MediaWork, metadata?: MovieMetadata) {
  const parts: string[] = [];
  if (metadata?.year) parts.push(String(metadata.year));
  if (work.isSeries) {
    const seasons = work.seasons.filter((season) => season > 0).length;
    if (seasons > 1) parts.push(`${seasons} 季`);
    parts.push(`${uniqueEpisodes(work.files).length} 集`);
  } else if (versionCountOf(work) > 1) parts.push(`${versionCountOf(work)} 个版本`);
  return parts.join(" · ") || "影片";
}

function MovieCard({
  work,
  metadata,
  onMetadata,
  onOpen,
  onNavigate,
  progress,
  onMark,
  offlineMenu,
}: {
  work: MediaWork;
  metadata?: MovieMetadata;
  onMetadata: (metadata: MovieMetadata) => void;
  onOpen: () => void;
  onNavigate: (route: Route) => void;
  progress: WorkProgress;
  onMark: (fileIds: string[], watched: boolean) => void;
  /** 下载以离线观看 and the like, for a film from the cloud. */
  offlineMenu: { label: string; action: () => void }[];
}) {
  const player = usePlayer();
  const card = useRef<HTMLDivElement>(null);
  const requested = useRef(!!metadata);
  const first = work.files[0];
  const opening = work.files.some((file) => file.id === player.openingId);

  useEffect(() => {
    const element = card.current;
    if (!element || requested.current) return;
    const observer = new IntersectionObserver(
      (entries) => {
        if (!entries.some((entry) => entry.isIntersecting)) return;
        observer.disconnect();
        requested.current = true;
        getMovieMetadata(work).then(onMetadata).catch(() => undefined);
      },
      { rootMargin: "300px" },
    );
    observer.observe(element);
    return () => observer.disconnect();
    // Metadata is fetched once per work as it scrolls into view.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [first.id, work.title]);

  const title = displayTitleOf(work, metadata);
  // 播放 continues where the viewer is: the episode begun, or the one after the last finished.
  const play = () => void player.play(progress.next ?? first);
  const folder = containingFolder(first);
  const status = progressLabel(work, progress);
  const subtitle = status ? (work.isSeries && !progress.done ? `${status} · 共 ${progress.total} 集` : status) : workSubtitle(work, metadata);
  const started = progress.watched.size > 0 || progress.partial.size > 0;
  const inOrder = work.isSeries ? uniqueEpisodes(work.files) : work.files;
  return (
    <article
      ref={card}
      className="poster"
      onContextMenu={(event) =>
        void showContextMenu(event, [
          { label: progress.next ? "继续播放" : work.isSeries ? "播放第一集" : "播放", action: play },
          ...(started ? [{ label: work.isSeries ? "从第一集播放" : "从头播放", action: () => void player.play(first, { fromStart: true }) }] : []),
          { label: "显示简介", action: onOpen },
          "separator",
          progress.done
            ? { label: "标记为未看过", action: () => onMark(work.files.map((file) => file.id), false) }
            : { label: "标记为已看过", action: () => onMark(inOrder.map((file) => file.id), true) },
          ...offlineMenu,
          "separator",
          {
            label: "在文件中显示",
            enabled: !!folder,
            action: () => folder && onNavigate({ name: "storage", accountId: first.accountId, path: folder }),
          },
        ])
      }
    >
      <div className={`poster-art ${metadata?.posterUrl ? "has-image" : ""}`}>
        <button type="button" className="poster-hit" aria-label={`${title}，${subtitle}`} onClick={onOpen}>
          {metadata?.posterUrl ? (
            <img src={metadata.posterUrl} alt="" loading="lazy" draggable={false} />
          ) : (
            <span className="poster-fallback">
              <Film size={22} strokeWidth={1.4} />
              <span>{work.title}</span>
            </span>
          )}
          {metadata && metadata.rating > 0 && (
            <span className="poster-rating" aria-label={`评分 ${metadata.rating.toFixed(1)}`}>
              <Star size={10} fill="currentColor" strokeWidth={0} />
              {metadata.rating.toFixed(1)}
            </span>
          )}
          {progress.done ? (
            <span className="poster-watched" title={work.isSeries ? "已看完" : "已看过"}>
              <Check size={12} strokeWidth={3} />
            </span>
          ) : (
            progress.fraction > 0 && (
              <span className="poster-progress" aria-hidden="true">
                <span style={{ width: `${Math.max(4, progress.fraction * 100)}%` }} />
              </span>
            )
          )}
        </button>
        <button
          type="button"
          className={`poster-play ${opening ? "busy" : ""}`}
          aria-label={`播放 ${title}`}
          title="播放"
          tabIndex={-1}
          onClick={play}
        >
          {opening ? <LoaderCircle className="spin" size={20} /> : <Play size={20} fill="currentColor" strokeWidth={0} />}
        </button>
      </div>
      <button type="button" className="poster-caption" tabIndex={-1} onClick={onOpen}>
        <div className="poster-title truncate" title={title}>
          {title}
        </div>
        <div className={`poster-subtitle truncate ${status && !progress.done ? "in-progress" : ""}`}>{subtitle}</div>
      </button>
    </article>
  );
}
