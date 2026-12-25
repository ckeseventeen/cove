import { useCallback, useEffect, useMemo, useRef, useState, type CSSProperties } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { ChevronDown, ChevronLeft, ChevronRight, Menu, PanelLeft, Trash2 } from "lucide-react";
import { workProgress, type MediaWork } from "../lib/media";
import { isEditableTarget, isTauri, onMenuAction, showContextMenu, triggerMenuShortcut } from "../lib/native";
import { isWindows, onlyPrimaryKey, shortcutLabel } from "../lib/platform";
import { demoEnabled, type Account, type MediaFile, type MediaSource, type Playlist } from "../lib/nimbus";
import { MusicDock } from "../player/MiniPlayer";
import { NowPlaying } from "../player/NowPlaying";
import { PlayerPanel } from "../player/PlayerPanel";
import { PlayerProvider, usePlayer } from "../player/PlayerProvider";
import { Alert, type AlertRequest } from "../ui/Alert";
import { EmptyState } from "../ui/controls";
import { MenuHost } from "../ui/MenuHost";
import { isModalOpen } from "../ui/Sheet";
import { Toasts, useToasts, type Notify } from "../ui/Toasts";
import { WindowControls } from "../ui/WindowControls";
import { AddStorageSheet } from "../views/AddStorageSheet";
import { HelpView } from "../views/HelpView";
import { HomeView } from "../views/HomeView";
import { MovieDetailSheet } from "../views/MovieDetailSheet";
import { CoursesView } from "../views/CoursesView";
import { DocumentsView } from "../views/DocumentsView";
import { MoviesView } from "../views/MoviesView";
import { MusicView } from "../views/MusicView";
import { PlaylistView } from "../views/PlaylistView";
import { SmartPlaylistView } from "../views/SmartPlaylistView";
import { SearchView } from "../views/SearchView";
import { SettingsView } from "../views/SettingsView";
import { StorageView, type ClipboardEntry } from "../views/StorageView";
import {
  canGoBack,
  canGoForward,
  currentRoute,
  goBack,
  goForward,
  initialHistory,
  navigate as push,
  pruneHistory,
  type History,
  type Route,
} from "./navigation";
import { PlaylistActionsContext, type PlaylistActions } from "./playlistActions";
import { Sidebar } from "./Sidebar";
import { SOURCE_KINDS } from "./sourceKinds";
import { useLibrary, type Library } from "./useLibrary";

const INTERACTIVE = "button, input, select, textarea, a, [role='button'], [role='slider'], .no-drag";

/** Drag the window from empty toolbar space; double-click zooms, as in AppKit. */
function windowMouseDown(event: React.MouseEvent) {
  if (event.button !== 0 || !isTauri() || (event.target as Element).closest(INTERACTIVE)) return;
  event.preventDefault();
  event.stopPropagation();
  const window = getCurrentWindow();
  if (event.detail === 2) void window.toggleMaximize().catch(() => undefined);
  else void window.startDragging().catch(() => undefined);
}

export function MainWindow() {
  const { toasts, notify, dismiss } = useToasts();
  const library = useLibrary(notify);
  return (
    <PlayerProvider
      notify={notify}
      onPlaybackStarted={library.playbackStarted}
      songs={library.songs}
      recent={library.recent}
      loaded={library.loaded}
    >
      <Shell library={library} notify={notify} />
      <Toasts toasts={toasts} onDismiss={dismiss} />
      <MenuHost />
    </PlayerProvider>
  );
}

function initialSidebar() {
  try {
    return localStorage.getItem("cove-sidebar") !== "hidden";
  } catch {
    return true;
  }
}

function Shell({ library, notify }: { library: Library; notify: Notify }) {
  const player = usePlayer();
  const [history, setHistory] = useState<History>(initialHistory);
  const [sidebar, setSidebar] = useState(initialSidebar);
  const [query, setQuery] = useState("");
  const [clipboard, setClipboard] = useState<ClipboardEntry | null>(null);
  const [addingStorage, setAddingStorage] = useState(false);
  const [alert, setAlert] = useState<AlertRequest | null>(null);
  const [detail, setDetail] = useState<MediaWork | null>(null);
  const [editingPlaylist, setEditingPlaylist] = useState<string | null>(null);
  const searchInput = useRef<HTMLInputElement>(null);
  const content = useRef<HTMLDivElement>(null);
  const scrollPositions = useRef(new Map<number, number>());
  const returnFromSearch = useRef<History | null>(null);
  const route = currentRoute(history);

  const historyRef = useRef(history);
  historyRef.current = history;

  /** Move through history, remembering where the page was scrolled. */
  const moveTo = useCallback((result: History) => {
    const current = historyRef.current;
    if (result === current) return;
    if (content.current) scrollPositions.current.set(current.index, content.current.scrollTop);
    historyRef.current = result;
    setHistory(result);
  }, []);

  // Choosing any destination leaves Now Playing, as in Music.
  const { setFullScreen } = player;
  const navigate = useCallback(
    (next: Route, options?: { replace?: boolean }) => {
      setFullScreen(false);
      const result = push(historyRef.current, next, options);
      if (result !== historyRef.current) scrollPositions.current.delete(result.index);
      moveTo(result);
      if (next.name !== "search") {
        setQuery("");
        returnFromSearch.current = null;
      }
    },
    [moveTo, setFullScreen],
  );

  // New pages start at the top; back and forward return to where you were.
  useEffect(() => {
    const top = scrollPositions.current.get(history.index) ?? 0;
    const frame = requestAnimationFrame(() => content.current?.scrollTo({ top }));
    return () => cancelAnimationFrame(frame);
  }, [history]);

  // Back and Forward to a search bring its query back into the search field.
  const travel = useCallback(
    (result: History) => {
      setFullScreen(false);
      moveTo(result);
      const destination = currentRoute(result);
      setQuery(destination.name === "search" ? destination.query : "");
    },
    [moveTo, setFullScreen],
  );
  const back = useCallback(() => travel(goBack(historyRef.current)), [travel]);
  const forward = useCallback(() => travel(goForward(historyRef.current)), [travel]);

  const toggleSidebar = useCallback(() => {
    setSidebar((value) => {
      try {
        localStorage.setItem("cove-sidebar", value ? "hidden" : "visible");
      } catch {
        // Preferences are best effort.
      }
      return !value;
    });
  }, []);

  const onQuery = (value: string) => {
    setQuery(value);
    const current = historyRef.current;
    const searching = currentRoute(current).name === "search";
    if (value.trim()) {
      // Typing shows the results, even from Now Playing; each keystroke refines the same page.
      if (!searching) returnFromSearch.current = current;
      navigate({ name: "search", query: value }, { replace: searching });
    } else if (searching && returnFromSearch.current) {
      moveTo(returnFromSearch.current);
      returnFromSearch.current = null;
    } else if (searching) {
      moveTo(push(current, { name: "search", query: "" }, { replace: true }));
    }
  };

  // Now Playing takes the whole window, like Music's full-screen player: the sidebar steps aside
  // (the saved choice is untouched) and the panel button can still bring it back for a moment.
  const immersive = player.fullScreen && !!player.nowPlaying && !player.isVideo;
  const [peek, setPeek] = useState(false);
  useEffect(() => setPeek(false), [immersive]);
  const sidebarShown = immersive ? peek : sidebar;
  const toggleSidebarView = useCallback(() => (immersive ? setPeek((value) => !value) : toggleSidebar()), [immersive, toggleSidebar]);

  const focusSearch = useCallback(() => {
    if (!sidebarShown) toggleSidebarView();
    requestAnimationFrame(() => searchInput.current?.select());
  }, [sidebarShown, toggleSidebarView]);

  const confirmRemoveAccount = useCallback(
    (account: Account) =>
      setAlert({
        title: `移除“${account.label}”？`,
        message:
          "Cove 会移除这个账号、它的媒体文件夹与本地索引，包括播放进度和播放列表中的条目。存储中的文件不会被删除。如果只是登录失效，请在“设置”中改用“重新连接…”。",
        icon: <Trash2 size={28} color="var(--red)" />,
        confirmLabel: "移除",
        destructive: true,
        onConfirm: async () => {
          if (await library.removeAccount(account)) {
            moveTo(pruneHistory(historyRef.current, (item) => item.name === "storage" && item.accountId === account.id));
          }
        },
      }),
    [library, moveTo],
  );

  const confirmRemoveSource = useCallback(
    (source: MediaSource) =>
      setAlert({
        title: `移除“${source.label}”？`,
        message: `其中的${SOURCE_KINDS[source.kind].contents}会从资料库中移除。存储中的文件不会被删除。`,
        icon: <Trash2 size={28} color="var(--red)" />,
        confirmLabel: "移除",
        destructive: true,
        onConfirm: async () => {
          if (!(await library.removeSource(source))) return;
          moveTo(
            pruneHistory(
              historyRef.current,
              (item) => (item.name === "movies" || item.name === "music" || item.name === "documents" || item.name === "courses") && item.sourceId === source.id,
            ),
          );
        },
      }),
    [library, moveTo],
  );

  const newPlaylist = useCallback(
    async (songs: MediaFile[] = []) => {
      const created = await library.createPlaylist(songs);
      if (!created) return;
      if (!sidebar) toggleSidebar();
      navigate({ name: "playlist", id: created.id });
      setEditingPlaylist(created.id);
    },
    [library, navigate, sidebar, toggleSidebar],
  );

  const confirmDeletePlaylist = useCallback(
    (playlist: Playlist) =>
      setAlert({
        title: `删除“${playlist.name}”？`,
        message: "只会删除这个播放列表。其中的歌曲仍保留在资料库和存储中。",
        icon: <Trash2 size={28} color="var(--red)" />,
        confirmLabel: "删除",
        destructive: true,
        onConfirm: async () => {
          if (await library.deletePlaylist(playlist)) {
            moveTo(pruneHistory(historyRef.current, (item) => item.name === "playlist" && item.id === playlist.id));
          }
        },
      }),
    [library, moveTo],
  );

  const playlistActions = useMemo<PlaylistActions>(
    () => ({
      playlists: library.playlists,
      add: (playlist, songs) => void library.addToPlaylist(playlist, songs),
      create: (songs) => void newPlaylist(songs),
    }),
    [library, newPlaylist],
  );

  // Menu bar commands (and their keyboard equivalents in the browser preview).
  const command = useRef<(id: string) => void>(() => undefined);
  command.current = (id: string) => {
    const music = !!player.nowPlaying && !player.isVideo;
    switch (id) {
      case "cove.settings":
        return navigate({ name: "settings" });
      case "cove.help":
        return navigate({ name: "help" });
      case "cove.add-storage":
        return setAddingStorage(true);
      case "cove.new-playlist":
        return void newPlaylist();
      case "cove.find":
        return focusSearch();
      case "cove.go.home":
        return navigate({ name: "home" });
      case "cove.go.movies":
        return navigate({ name: "movies" });
      case "cove.go.music":
        return navigate({ name: "music" });
      case "cove.go.documents":
        return navigate({ name: "documents" });
      case "cove.go.courses":
        return navigate({ name: "courses" });
      case "cove.back":
        return back();
      case "cove.forward":
        return forward();
      case "cove.toggle-sidebar":
        return toggleSidebarView();
      case "cove.show-lyrics":
        return player.togglePanel("lyrics");
      case "cove.show-queue":
        return player.togglePanel("queue");
    }
    if (!music) return;
    switch (id) {
      case "cove.play-pause":
        return player.togglePlay();
      case "cove.stop":
        return player.stop();
      case "cove.next":
        return player.next();
      case "cove.previous":
        return player.previous();
      case "cove.volume-up":
        return player.changeVolume(10);
      case "cove.volume-down":
        return player.changeVolume(-10);
      case "cove.shuffle":
        return player.toggleShuffle();
      case "cove.repeat":
        return player.cycleRepeat();
    }
  };

  useEffect(() => onMenuAction((id) => command.current(id)), []);

  // Browser layout fixture (tests/music-layout.html): start a song with long lyrics.
  const fixtureStarted = useRef(false);
  useEffect(() => {
    if (fixtureStarted.current || !demoEnabled || !library.songs.length) return;
    if (new URLSearchParams(window.location.search).get("fixture") !== "music") return;
    fixtureStarted.current = true;
    void player.play(library.songs[0], { queue: library.songs.slice(0, 12), fromStart: true });
    player.setPanel("lyrics");
  }, [library.songs, player]);

  useEffect(() => {
    const keys: Record<string, string> = {
      f: "cove.find",
      ",": "cove.settings",
      n: "cove.add-storage",
      "1": "cove.go.home",
      "2": "cove.go.movies",
      "3": "cove.go.music",
      "4": "cove.go.documents",
      "5": "cove.go.courses",
      "[": "cove.back",
      "]": "cove.forward",
      ArrowRight: "cove.next",
      ArrowLeft: "cove.previous",
      ArrowUp: "cove.volume-up",
      ArrowDown: "cove.volume-down",
      "/": "cove.help",
    };
    const onKey = (event: KeyboardEvent) => {
      if (player.isVideo) return;
      // Back and forward as in Explorer. They are taken from the web view before this sees them
      // (blockBrowserKeys in native.ts), so they come ahead of the check below.
      if (isWindows && event.altKey && !event.ctrlKey && !event.shiftKey && (event.key === "ArrowLeft" || event.key === "ArrowRight")) {
        if (isModalOpen() || isEditableTarget(event.target)) return;
        event.preventDefault();
        command.current(event.key === "ArrowLeft" ? "cove.back" : "cove.forward");
        return;
      }
      // A focused list or control already used the key (Space opening a document, ⌘↑ in Files).
      if (event.defaultPrevented) return;
      // In the native app these arrive through the menu bar instead.
      if (!isTauri() && onlyPrimaryKey(event) && keys[event.key]) {
        if (isEditableTarget(event.target) && event.key.startsWith("Arrow")) return;
        event.preventDefault();
        command.current(keys[event.key]);
        return;
      }
      if (event.metaKey || event.ctrlKey || event.altKey || isModalOpen() || isEditableTarget(event.target)) return;
      if (event.code === "Space" && !(event.target instanceof HTMLButtonElement) && player.nowPlaying && !player.isVideo) {
        event.preventDefault();
        player.togglePlay();
      }
    };
    // The mouse's side buttons, as in Explorer and the browsers.
    const onMouse = (event: MouseEvent) => {
      if ((event.button !== 3 && event.button !== 4) || player.isVideo || isModalOpen()) return;
      event.preventDefault();
      command.current(event.button === 3 ? "cove.back" : "cove.forward");
    };
    window.addEventListener("keydown", onKey);
    window.addEventListener("mouseup", onMouse);
    return () => {
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("mouseup", onMouse);
    };
  }, [player]);

  const account = route.name === "storage" ? library.accounts.find((item) => item.id === route.accountId) : undefined;

  const page = (() => {
    switch (route.name) {
      case "home":
        return <HomeView library={library} notify={notify} onNavigate={navigate} onOpenWork={setDetail} onAddStorage={() => setAddingStorage(true)} />;
      case "storage":
        return account ? (
          <StorageView
            key={account.id}
            library={library}
            account={account}
            path={route.path}
            clipboard={clipboard}
            onClipboard={setClipboard}
            onNavigate={navigate}
            onRemoveSource={confirmRemoveSource}
            notify={notify}
          />
        ) : (
          <div className="page">
            <EmptyState title={library.loaded ? "这个位置已不可用" : "正在载入…"} message={library.loaded ? "它可能已被移除。" : undefined} />
          </div>
        );
      case "movies":
        return <MoviesView key={route.sourceId ?? "all"} library={library} sourceId={route.sourceId} onOpenWork={setDetail} onNavigate={navigate} />;
      case "music":
        return <MusicView key={route.sourceId ?? "all"} library={library} sourceId={route.sourceId} album={route.album} onNavigate={navigate} />;
      case "smart":
        return <SmartPlaylistView library={library} list={route.list} onNavigate={navigate} />;
      case "playlist":
        return <PlaylistView key={route.id} library={library} playlistId={route.id} onNavigate={navigate} />;
      case "courses":
        return <CoursesView key={route.sourceId ?? "all"} library={library} sourceId={route.sourceId} course={route.course} onNavigate={navigate} notify={notify} />;
      case "documents":
        return <DocumentsView key={route.sourceId ?? "all"} library={library} sourceId={route.sourceId} onNavigate={navigate} notify={notify} />;
      case "search":
        return <SearchView key={route.query.trim()} query={route.query} library={library} notify={notify} onNavigate={navigate} onOpenWork={setDetail} />;
      case "settings":
        return (
          <SettingsView
            library={library}
            notify={notify}
            onNavigate={navigate}
            onAddStorage={() => setAddingStorage(true)}
            onRemoveAccount={confirmRemoveAccount}
            onRemoveSource={confirmRemoveSource}
          />
        );
      case "help":
        return <HelpView />;
    }
  })();

  const dockVisible = !!player.nowPlaying && !player.isVideo;

  const runMenuCommand = (id: string) => {
    if (!triggerMenuShortcut(id)) command.current(id);
  };

  const openAppMenu = (event: React.MouseEvent) => {
    void showContextMenu(event, [
      {
        label: "文件",
        submenu: [
          { label: "添加存储…", action: () => runMenuCommand("cove.add-storage") },
          { label: "新建文件夹", action: () => runMenuCommand("cove.new-folder") },
          { label: "新建播放列表", action: () => runMenuCommand("cove.new-playlist") },
          "separator",
          { label: "设置…", action: () => runMenuCommand("cove.settings") },
          "separator",
          { label: "退出", action: () => runMenuCommand("cove.quit") },
        ],
      },
      {
        label: "查看",
        submenu: [
          { label: "首页", action: () => runMenuCommand("cove.go.home") },
          { label: "影视", action: () => runMenuCommand("cove.go.movies") },
          { label: "音乐", action: () => runMenuCommand("cove.go.music") },
          { label: "文档", action: () => runMenuCommand("cove.go.documents") },
          { label: "课程", action: () => runMenuCommand("cove.go.courses") },
          "separator",
          { label: "显示/隐藏边栏", action: () => runMenuCommand("cove.toggle-sidebar") },
          { label: "歌词", action: () => runMenuCommand("cove.show-lyrics") },
          { label: "待播清单", action: () => runMenuCommand("cove.show-queue") },
          "separator",
          { label: "实际大小", action: () => runMenuCommand("cove.zoom-reset") },
          { label: "放大", action: () => runMenuCommand("cove.zoom-in") },
          { label: "缩小", action: () => runMenuCommand("cove.zoom-out") },
          "separator",
          { label: "全屏", action: () => runMenuCommand("cove.fullscreen") },
        ],
      },
      {
        label: "控制",
        submenu: [
          { label: "播放/暂停", action: () => runMenuCommand("cove.play-pause") },
          { label: "停止", action: () => runMenuCommand("cove.stop") },
          { label: "下一首", action: () => runMenuCommand("cove.next") },
          { label: "上一首", action: () => runMenuCommand("cove.previous") },
          "separator",
          { label: "增大音量", action: () => runMenuCommand("cove.volume-up") },
          { label: "减小音量", action: () => runMenuCommand("cove.volume-down") },
          "separator",
          { label: "随机播放", action: () => runMenuCommand("cove.shuffle") },
          { label: "重复", action: () => runMenuCommand("cove.repeat") },
        ],
      },
      "separator",
      { label: "Cove 帮助", action: () => runMenuCommand("cove.help") },
    ]);
  };

  return (
    <div
      className="window"
      data-sidebar={sidebarShown ? "visible" : "hidden"}
      data-now-playing={immersive ? "" : undefined}
      data-dock={dockVisible ? "visible" : undefined}
      data-video={player.isVideo ? "" : undefined}
      style={{ "--panel-width": player.panel && !player.fullScreen ? "332px" : "0px" } as CSSProperties}
    >
      <Sidebar
        ref={searchInput}
        route={route}
        library={library}
        query={query}
        onQuery={onQuery}
        onSearchKey={(event) => {
          // Enter shows the results, also when Now Playing covers them.
          if (event.key === "Enter" && query.trim()) navigate({ name: "search", query });
        }}
        onNavigate={navigate}
        onAddStorage={() => setAddingStorage(true)}
        onRemoveAccount={confirmRemoveAccount}
        onRemoveSource={confirmRemoveSource}
        onNewPlaylist={() => void newPlaylist()}
        onDeletePlaylist={confirmDeletePlaylist}
        editingPlaylist={editingPlaylist}
        onEditPlaylist={setEditingPlaylist}
        onWindowMouseDown={windowMouseDown}
        onToggleSidebar={toggleSidebarView}
        onOpenAppMenu={openAppMenu}
      />
      <div className="main">
        <header className="toolbar" onMouseDown={windowMouseDown}>
          <div className="toolbar-group">
            {!sidebarShown && isWindows && (
              <>
                <div className="toolbar-brand" aria-hidden="true">
                  <span className="sidebar-brand-mark small">
                    <svg width="13" height="13" viewBox="0 0 64 64" fill="none">
                      <path d="M12 39c6-9 14-9 20 0s14 9 20 0" stroke="currentColor" strokeWidth="6.5" strokeLinecap="round" />
                      <path d="M12 24c6-7 14-7 20 0s14 7 20 0" stroke="currentColor" strokeOpacity="0.68" strokeWidth="5.5" strokeLinecap="round" />
                    </svg>
                  </span>
                  <span className="sidebar-brand-name">Cove</span>
                </div>
                <button className="icon-btn" title="菜单" aria-label="打开应用菜单" onClick={openAppMenu}>
                  <Menu size={16} />
                </button>
              </>
            )}
            {!sidebarShown && (
              <button className="icon-btn" title={`显示边栏 (${shortcutLabel("⌃⌘S")})`} aria-label="显示边栏" onClick={toggleSidebarView}>
                <PanelLeft size={17} />
              </button>
            )}
            <div className="toolbar-nav">
              <button className="icon-btn" title={`返回 (${shortcutLabel("⌘[")})`} aria-label="返回" disabled={!canGoBack(history)} onClick={back}>
                <ChevronLeft size={18} />
              </button>
              <button className="icon-btn" title={`前进 (${shortcutLabel("⌘]")})`} aria-label="前进" disabled={!canGoForward(history)} onClick={forward}>
                <ChevronRight size={18} />
              </button>
            </div>
          </div>
          <div className="toolbar-center">{immersive && <span className="toolbar-now-label">正在播放</span>}</div>
          <div className="toolbar-group trailing">
            {immersive && (
              <button className="btn capsule toolbar-dismiss" onClick={() => player.setFullScreen(false)}>
                <ChevronDown size={15} />
                返回资料库
              </button>
            )}
            {isWindows && <WindowControls />}
          </div>
        </header>
        <div className="main-body">
          <main ref={content} className={`content ${route.name === "storage" ? "flush" : ""}`}>
            <PlaylistActionsContext.Provider value={playlistActions}>{page}</PlaylistActionsContext.Provider>
          </main>
          <PlayerPanel />
        </div>
        {/* Over the whole column, under the toolbar, so its backdrop runs up behind the toolbar. */}
        <NowPlaying />
        <MusicDock />
      </div>

      {addingStorage && (
        <AddStorageSheet
          onClose={() => setAddingStorage(false)}
          onAdded={(added) => {
            library.addAccount(added);
            notify(`已连接“${added.label}”`, "success");
            navigate({ name: "storage", accountId: added.id, path: "/" });
          }}
        />
      )}
      {detail && (
        <MovieDetailSheet
          key={detail.id}
          work={detail}
          metadata={library.movieMetadata[detail.id]}
          onClose={() => setDetail(null)}
          onMetadata={library.setMovieMetadata}
          onNavigate={navigate}
          notify={notify}
          progress={workProgress(detail, library.savedById)}
          onMark={library.markWatched}
          offline={{
            states: library.offline,
            cloud: !["local", "smb"].includes(library.accounts.find((account) => account.id === detail.files[0].accountId)?.provider ?? "local"),
            run: (kind, ids) => (kind === "download" ? void library.download(ids) : kind === "cancel" ? library.cancelDownload(ids) : library.removeDownload(ids)),
          }}
        />
      )}
      {alert && <Alert request={alert} onClose={() => setAlert(null)} />}
    </div>
  );
}
