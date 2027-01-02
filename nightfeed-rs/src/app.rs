use crate::addons::{self, CatalogAddonInfo, InstalledAddonInfo};
use crate::ftp;
use crate::hunt::{self, pick_next_candidate, tried_episode_key, tried_movie_key};
use crate::imdb;
use crate::library_scan::{
    self, FolderScanImportOutcome, FolderScanPreview, ManualMediaKind, ParsedManualTorrent,
    ScanMatchStatus, ScanScope,
};
use crate::live_tv::{self, LiveTvManager};
use crate::mcp::{self, McpEvent, McpManager};
use crate::nfo;
use crate::plex_control::{self, PlexStatus};
use crate::poster_cache::PosterCache;
use crate::search::{self, filter_quality_results, summarize_auto_rejects};
use crate::store::{
    self, append_log, episode_key, find_local_movie, normalize_settings,
    preserve_show_state_on_refresh, read_latest_log_tail_with_size,
    refresh_show_air_dates_in_memory, refresh_show_local_statuses, save_app_data,
    scan_all_local_statuses, LocalScanSummary, TvRootIndex,
};
use crate::sys_win;
use crate::telegram::{self, TelegramEvent, TelegramManager};
use crate::theme::{
    badge, badge_colors, card, danger_btn, divider, draw_nav_icon, field_label, filter_pill,
    font_bold, font_semibold, ghost_btn, hero_backdrop_shape, humanize_addon_key, indexer_card,
    input_singleline, num_edit_i32, num_edit_u16, num_edit_u32, num_edit_u64, num_edit_u8,
    num_edit_usize, paint_rounded_image, paint_vertical_gradient, primary_btn, section_card,
    setting_row, setting_toggle_row, settings_nav_item, slim_progress, small_ghost_btn,
    small_primary_btn, small_soft_btn, soft_btn, subtab_pill, text_bold, text_dim, text_mono,
    text_muted, text_semibold, toggle_switch, NavIcon, BG_CARD, BG_HOVER, BG_INPUT, BG_MAIN,
    BG_ROW_HOVER, BG_SIDEBAR, BG_TABLE_HEAD, BORDER, BORDER_STRONG, BORDER_SUBTLE, GOLD, GOLD_DIM,
    GOLD_INK, GOLD_SOFT, OK_GREEN, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, WARN_RED,
};
use crate::torrent_engine::{DownloadTarget, EngineEvent, StartDownloadRequest, TorrentEngine};
use crate::tvmaze;
use crate::types::{
    AppData, DownloadItem, LiveTvChannel, LiveTvTestResult, Movie, MovieSearchResult,
    QualityRules, SearchResult, Show, TelegramRequest, TorrentCandidate, TvSearchResult,
    UpdateInfo, VpnConnectionState, APP_VERSION,
};
use crate::updater::{self, UpdateCheckResult};
use crate::vpn::{self, OpenVpnReleaseInfo, OpenVpnUpdateCheck, VpnManager};
use crate::web_portal::{self, PortalEvent, WebPortalManager};
use chrono::{Datelike, Duration, Local, Utc};
use egui::{Align, Color32, Frame, Layout, RichText, Rounding, ScrollArea, Shadow, Stroke, Ui, Vec2};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use tokio::runtime::Handle;
use tokio::sync::mpsc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Library,
    Calendar,
    Movies,
    Downloads,
    Requests,
    Addons,
    LibraryCount,
    Plex,
    LiveTv,
    Settings,
    Logs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LibraryFilter {
    All,
    Missing,
    Downloaded,
    Paused,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MovieFilter {
    All,
    Missing,
    Downloaded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LiveTvSubTab {
    Iptv,
    Custom,
    Source,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsSection {
    Library,
    Quality,
    Downloads,
    Indexers,
    Vpn,
    LiveTv,
    Telegram,
    WebPortal,
    Ftp,
    Mcp,
    UpdatesBackup,
}

#[derive(Debug, Clone)]
enum TorrentSearchContext {
    Episode {
        show: Show,
        season: i32,
        episode: i32,
        episode_title: String,
    },
    Movie {
        movie: Movie,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AddShowPolicy {
    All,
    Future,
    Manual,
}

#[derive(Debug, Clone)]
struct ToastEntry {
    id: u64,
    message: String,
    is_err: bool,
    created_at: std::time::Instant,
}

enum BgEvent {
    TvSearchDone(Result<Vec<TvSearchResult>, String>),
    ShowFetched {
        show: Result<Show, String>,
        select_after: bool,
        policy: AddShowPolicy,
    },
    MovieSearchDone(Result<Vec<MovieSearchResult>, String>),
    MovieFetched {
        movie: Result<Movie, String>,
        select_after: bool,
    },
    RefreshAllProgress {
        done: usize,
        total: usize,
        updated: Option<Show>,
    },
    RefreshAllDone,
    TorrentSearchDone {
        results: Vec<SearchResult>,
        auto_start_best: bool,
    },
    HuntPlanned(Vec<StartDownloadRequest>),
    LocalStatusesRefreshed {
        shows: Vec<Show>,
        movies: Vec<Movie>,
        summary: LocalScanSummary,
        notify: bool,
    },
    UpdateChecked {
        res: Result<UpdateCheckResult, String>,
        quiet: bool,
    },
    UpdateDownloadProgress(u8),
    UpdateDownloaded(Result<PathBuf, String>),
    LiveTvRefreshed(Result<(Vec<LiveTvChannel>, Option<String>), String>),
    LiveTvChannelTested {
        channel_id: String,
        result: LiveTvTestResult,
    },
    TelegramTestDone(Result<(), String>),
    FtpTestDone(Result<String, String>),
    FtpUploadDone(Result<String, String>),
    AddonCatalogLoaded(Result<Vec<CatalogAddonInfo>, String>),
    OpenVpnUpdateChecked(Result<OpenVpnUpdateCheck, String>),
    OpenVpnDownloadProgress(u8),
    OpenVpnDownloaded(Result<PathBuf, String>),
    SaveFailed(String),
    OpenVpnRedetected {
        found: bool,
        version: Option<String>,
    },
    LogsLoaded(Option<PathBuf>, String, u64),
    FolderScanProgress(String),
    FolderScanPreviewReady(FolderScanPreview),
    FolderScanImportDone(FolderScanImportOutcome),
    ManualTorrentResolved(Result<(ParsedManualTorrent, Option<Show>, Option<Movie>), String>),
    TrailerFetched(Result<String, String>),
    FfmpegDownloadProgress(u8),
    FfmpegInstalled(Result<PathBuf, String>),
    PlexStatusLoaded(PlexStatus),
    PlexActionDone(Result<String, String>),
    StagingCleaned {
        removed: usize,
        bytes_freed: u64,
        quiet: bool,
    },
}

/// Dedicated OS thread-pool handles created in `main.rs` so torrent peer I/O,
/// background services (VPN/Live TV/Telegram/Portal/MCP), and media/indexer/UI work
/// never contend with each other or stall the UI thread.
pub struct AppRuntimes {
    pub torrent: Handle,
    pub services: Handle,
    pub media: Handle,
}

fn fmt_bytes(b: u64) -> String {
    if b == 0 {
        return "—".into();
    }
    let gb = b as f64 / (1024.0 * 1024.0 * 1024.0);
    if gb >= 1.0 {
        format!("{:.2} GB", gb)
    } else {
        format!("{:.0} MB", b as f64 / (1024.0 * 1024.0))
    }
}

fn fmt_torrent_added(ts: Option<i64>) -> String {
    let Some(secs) = ts else {
        return "—".into();
    };
    chrono::DateTime::<Utc>::from_timestamp(secs, 0)
        .map(|dt| dt.with_timezone(&Local).format("%Y-%m-%d").to_string())
        .unwrap_or_else(|| "—".into())
}

fn fmt_speed(bps: f64) -> String {
    if bps <= 1.0 {
        return "0 KB/s".into();
    }
    let mb = bps / (1024.0 * 1024.0);
    if mb >= 1.0 {
        format!("{:.2} MB/s", mb)
    } else {
        format!("{:.0} KB/s", bps / 1024.0)
    }
}

pub struct NightfeedApp {
    rt: Handle,
    save_tx: mpsc::UnboundedSender<AppData>,
    data: AppData,
    posters: PosterCache,
    vpn: VpnManager,
    engine: TorrentEngine,
    engine_rx: mpsc::UnboundedReceiver<EngineEvent>,
    live_tv: LiveTvManager,
    telegram: TelegramManager,
    tg_rx: mpsc::UnboundedReceiver<TelegramEvent>,
    web_portal: WebPortalManager,
    portal_rx: mpsc::UnboundedReceiver<PortalEvent>,
    mcp: McpManager,
    mcp_rx: mpsc::UnboundedReceiver<McpEvent>,
    live_downloads: Vec<DownloadItem>,
    tab: Tab,

    // Library state
    lib_filter: LibraryFilter,
    lib_query: String,
    tv_search_input: String,
    tv_searching: bool,
    tv_search_results: Vec<TvSearchResult>,
    pending_add_show: Option<TvSearchResult>,
    selected_show_id: Option<i64>,
    selected_season: Option<i32>,
    selected_shows_bulk: HashSet<i64>,
    refreshing_all: bool,
    refresh_progress: (usize, usize),
    scanning_disks: bool,

    // Folder Scan & Mass Import modal state
    scan_modal_open: bool,
    scan_scope: ScanScope,
    scan_running: bool,
    scan_importing: bool,
    scan_progress_msg: String,
    scan_preview: Option<FolderScanPreview>,
    scan_import_result: Option<FolderScanImportOutcome>,

    // Movies state
    movie_filter: MovieFilter,
    movie_query: String,
    movie_search_input: String,
    movie_searching: bool,
    movie_search_results: Vec<MovieSearchResult>,
    selected_movie_id: Option<i64>,
    selected_movies_bulk: HashSet<i64>,

    // Manual Magnet / .torrent upload state (Downloads screen)
    manual_torrent_open: bool,
    manual_magnet_input: String,
    manual_media_kind: ManualMediaKind,
    manual_title_override: String,
    manual_season_override: String,
    manual_episode_override: String,
    manual_year_override: String,
    manual_torrent_busy: bool,
    manual_torrent_error: Option<String>,

    // Torrent Search Modal state
    torrent_search_ctx: Option<TorrentSearchContext>,
    torrent_searching: bool,
    torrent_results: Vec<SearchResult>,

    // Auto-hunt & periodic refresh scheduler state
    hunting: bool,
    hunt_was_quiet: bool,
    refresh_was_quiet: bool,
    startup_hunt_done: bool,
    pending_restore_downloads: Vec<DownloadItem>,
    last_dl_persist: std::time::Instant,
    started_at: std::time::Instant,
    last_scheduled_cycle: std::time::Instant,
    last_vpn_session_key: (Option<String>, u64),
    vpn_recovery_retry_at: Option<std::time::Instant>,

    // Calendar state
    calendar_week_offset: i64,

    // Settings / Updater state
    settings_dirty: bool,
    update_checking: bool,
    update_downloading: bool,
    update_progress: Option<u8>,
    update_available: Option<UpdateInfo>,
    update_installer_path: Option<PathBuf>,
    update_downloaded_version: Option<String>,
    update_message: Option<String>,
    update_error: Option<String>,
    last_update_check: std::time::Instant,

    // OpenVPN update checker state
    ovpn_checking: bool,
    ovpn_downloading: bool,
    ovpn_progress: Option<u8>,
    ovpn_available: Option<OpenVpnReleaseInfo>,
    ovpn_installer_path: Option<PathBuf>,
    ovpn_message: Option<String>,
    ovpn_error: Option<String>,
    last_ovpn_check: std::time::Instant,

    // Logs state
    log_path: Option<PathBuf>,
    log_text: String,
    log_size_bytes: u64,
    log_filter: String,
    log_newest_bottom: bool,
    log_live: bool,
    last_log_poll: std::time::Instant,

    // Live TV FFmpeg installer & auto-refresh state
    ffmpeg_downloading: bool,
    ffmpeg_progress: Option<u8>,
    last_livetv_auto_refresh: std::time::Instant,
    startup_livetv_checked: bool,

    // Telegram daily briefing scheduler
    last_briefing_check: std::time::Instant,
    startup_briefing_checked: bool,

    // Built-in Plex Control view state
    plex_status: PlexStatus,
    plex_loading: bool,
    plex_token_input: String,
    plex_loaded_once: bool,

    // Milestone 3 UI state (Live TV, Telegram, Portal, FTP)
    livetv_tab: LiveTvSubTab,
    livetv_refreshing: bool,
    livetv_search: String,
    livetv_group: String,
    livetv_only_enabled: bool,
    livetv_page: usize,
    livetv_testing: HashSet<String>,
    livetv_test_results: HashMap<String, LiveTvTestResult>,
    livetv_epg_picker_for: Option<String>,
    livetv_epg_picker_query: String,
    livetv_copied_tag: Option<(&'static str, std::time::Instant)>,
    new_lib_ch_name: String,
    new_lib_ch_mode: String,
    new_lib_ch_show_id: Option<i64>,
    settings_section: SettingsSection,
    import_backup_pending: Option<(PathBuf, AppData)>,
    portal_new_password: String,
    ftp_testing: bool,
    tg_testing: bool,

    // Addons UI state
    installed_addons: Vec<InstalledAddonInfo>,
    addon_catalog: Vec<CatalogAddonInfo>,
    addon_catalog_loading: bool,
    addon_settings_cache: std::collections::HashMap<String, std::collections::HashMap<String, String>>,

    // Toast / Bottom-right notifications
    toasts: Vec<ToastEntry>,
    next_toast_id: u64,
    update_banner_dismissed: bool,
    ovpn_banner_dismissed: bool,
    kill_switch_banner_dismissed: bool,

    // Background channel
    bg_tx: mpsc::UnboundedSender<BgEvent>,
    bg_rx: mpsc::UnboundedReceiver<BgEvent>,
}

impl NightfeedApp {
    pub fn new(runtimes: AppRuntimes) -> Self {
        let mut data = store::load_app_data().unwrap_or_default();
        normalize_settings(&mut data.settings);
        // Instant zero-disk-I/O air-date check so newly aired episodes show `missing` immediately
        // without blocking window startup on slow HDD/network drives.
        for s in &mut data.shows {
            refresh_show_air_dates_in_memory(s, &data.episode_overrides);
        }
        let (bg_tx, bg_rx) = mpsc::unbounded_channel();
        let (ev_tx, engine_rx) = mpsc::unbounded_channel();
        let (tg_tx, tg_rx) = mpsc::unbounded_channel();
        let (portal_tx, portal_rx) = mpsc::unbounded_channel();
        let (mcp_tx, mcp_rx) = mpsc::unbounded_channel();

        // Serialized background persistence worker on `nf-media` so UI edits never stall on disk I/O
        let (save_tx, mut save_rx) = mpsc::unbounded_channel::<AppData>();
        {
            let tx_err = bg_tx.clone();
            runtimes.media.spawn(async move {
                while let Some(mut latest) = save_rx.recv().await {
                    // Coalesce bursty UI edits into a single atomic write of the newest snapshot
                    while let Ok(newer) = save_rx.try_recv() {
                        latest = newer;
                    }
                    let res = tokio::task::spawn_blocking(move || save_app_data(&latest))
                        .await
                        .map_err(|e| e.to_string())
                        .and_then(|r| r.map_err(|e| e.to_string()));
                    if let Err(e) = res {
                        let _ = tx_err.send(BgEvent::SaveFailed(e));
                    }
                }
            });
        }

        // Background services run on the dedicated `nf-services` pool
        let vpn = VpnManager::new(runtimes.services.clone(), &data.settings);
        if data.settings.vpn_enabled {
            vpn.connect(data.settings.clone());
        }
        // Torrent downloads & piece I/O run on the dedicated `nf-torrent` pool
        let engine = TorrentEngine::new(runtimes.torrent.clone(), ev_tx);
        let live_tv = LiveTvManager::new(
            runtimes.services.clone(),
            &data.settings,
            data.live_tv_lineup.clone(),
            data.shows.clone(),
            data.movies.clone(),
        );
        let telegram = TelegramManager::new(
            runtimes.services.clone(),
            &data.settings,
            data.shows.clone(),
            data.movies.clone(),
            data.telegram_requests.clone(),
            tg_tx,
        );
        let web_portal = WebPortalManager::new(
            runtimes.services.clone(),
            &data.settings,
            data.shows.clone(),
            data.movies.clone(),
            data.telegram_requests.clone(),
            portal_tx,
        );
        let mcp = McpManager::new(
            runtimes.services.clone(),
            &data.settings,
            data.shows.clone(),
            data.movies.clone(),
            data.telegram_requests.clone(),
            mcp_tx,
        );
        let installed_addons = addons::list_installed_addons();
        let addon_settings_cache = addons::read_addon_settings();

        let rt = runtimes.media;

        // Sync Windows Launch-on-Startup & Crash Watchdog off the UI thread
        {
            let startup = data.settings.launch_on_startup;
            let watchdog = data.settings.restart_on_crash;
            rt.spawn_blocking(move || {
                sys_win::sync_launch_on_startup(startup);
                sys_win::sync_crash_watchdog(watchdog);
            });
        }

        // Load initial log tail off the UI thread
        {
            let tx = bg_tx.clone();
            rt.spawn_blocking(move || {
                let (p, t, sz) = read_latest_log_tail_with_size(600);
                let _ = tx.send(BgEvent::LogsLoaded(p, t, sz));
            });
        }

        // Fast 1-pass background local disk status scan across ALL configured TV & movie roots
        // (off the UI thread!) so startup is instant and every library drive is checked.
        {
            let mut shows_bg = data.shows.clone();
            let mut movies_bg = data.movies.clone();
            let settings_bg = data.settings.clone();
            let overrides_bg = data.episode_overrides.clone();
            let tx = bg_tx.clone();
            rt.spawn_blocking(move || {
                let summary = scan_all_local_statuses(
                    &mut shows_bg,
                    &mut movies_bg,
                    &settings_bg,
                    &overrides_bg,
                );
                append_log(
                    "library",
                    &format!(
                        "Local disk scan complete: {}/{} episode(s) on disk across {} TV root(s), {}/{} movie(s) across {} movie root(s)",
                        summary.episodes_downloaded,
                        summary.episodes_total,
                        summary.tv_roots_mounted,
                        summary.movies_downloaded,
                        summary.movies_total,
                        summary.movie_roots_mounted,
                    ),
                );
                let _ = tx.send(BgEvent::LocalStatusesRefreshed {
                    shows: shows_bg,
                    movies: movies_bg,
                    summary,
                    notify: false,
                });
            });
        }

        // Quiet startup check for newer Nightfeed release (shows bottom-right update card)
        {
            let channel = data.settings.update_channel.clone();
            let tx = bg_tx.clone();
            rt.spawn(async move {
                tokio::time::sleep(std::time::Duration::from_secs(4)).await;
                let res = updater::check_for_updates(&channel)
                    .await
                    .map_err(|e| e.to_string());
                let _ = tx.send(BgEvent::UpdateChecked { res, quiet: true });
            });
        }

        // Quiet startup check for newer official OpenVPN Community Windows release (never auto-downloads)
        {
            let installed_ver = vpn.status().openvpn_version.clone();
            let tx = bg_tx.clone();
            rt.spawn(async move {
                tokio::time::sleep(std::time::Duration::from_secs(6)).await;
                let res = vpn::check_openvpn_update(installed_ver)
                    .await
                    .map_err(|e| e.to_string());
                let _ = tx.send(BgEvent::OpenVpnUpdateChecked(res));
            });
        }

        let pending_restore_downloads: Vec<DownloadItem> = data
            .downloads
            .iter()
            .filter(|d| {
                !d.magnet.trim().is_empty()
                    && matches!(
                        d.status.as_str(),
                        "downloading" | "queued" | "paused" | "metadata"
                    )
            })
            .cloned()
            .collect();

        append_log(
            "app",
            &format!(
                "Nightfeed Rust v{} started (shows={}, movies={}, vpn={}, livetv={}, tg={}, portal={}, pools=torrent+services+media)",
                APP_VERSION,
                data.shows.len(),
                data.movies.len(),
                data.settings.vpn_enabled,
                data.settings.live_tv_enabled,
                data.settings.telegram_enabled,
                data.settings.web_portal_enabled,
            ),
        );

        Self {
            posters: PosterCache::new(rt.clone()),
            vpn,
            engine,
            engine_rx,
            live_tv,
            telegram,
            tg_rx,
            web_portal,
            portal_rx,
            mcp,
            mcp_rx,
            live_downloads: Vec::new(),
            rt,
            save_tx,
            data,
            tab: Tab::Library,
            lib_filter: LibraryFilter::All,
            lib_query: String::new(),
            tv_search_input: String::new(),
            tv_searching: false,
            tv_search_results: Vec::new(),
            pending_add_show: None,
            selected_show_id: None,
            selected_season: None,
            selected_shows_bulk: HashSet::new(),
            refreshing_all: false,
            refresh_progress: (0, 0),
            scanning_disks: true,
            scan_modal_open: false,
            scan_scope: ScanScope::Both,
            scan_running: false,
            scan_importing: false,
            scan_progress_msg: String::new(),
            scan_preview: None,
            scan_import_result: None,
            movie_filter: MovieFilter::All,
            movie_query: String::new(),
            movie_search_input: String::new(),
            movie_searching: false,
            movie_search_results: Vec::new(),
            selected_movie_id: None,
            selected_movies_bulk: HashSet::new(),
            manual_torrent_open: false,
            manual_magnet_input: String::new(),
            manual_media_kind: ManualMediaKind::Auto,
            manual_title_override: String::new(),
            manual_season_override: String::new(),
            manual_episode_override: String::new(),
            manual_year_override: String::new(),
            manual_torrent_busy: false,
            manual_torrent_error: None,
            torrent_search_ctx: None,
            torrent_searching: false,
            torrent_results: Vec::new(),
            hunting: false,
            hunt_was_quiet: false,
            refresh_was_quiet: false,
            startup_hunt_done: false,
            pending_restore_downloads,
            last_dl_persist: std::time::Instant::now(),
            started_at: std::time::Instant::now(),
            last_scheduled_cycle: std::time::Instant::now(),
            last_vpn_session_key: (None, 0),
            vpn_recovery_retry_at: None,
            calendar_week_offset: 0,
            settings_dirty: false,
            update_checking: false,
            update_downloading: false,
            update_progress: None,
            update_available: None,
            update_installer_path: None,
            update_downloaded_version: None,
            update_message: None,
            update_error: None,
            last_update_check: std::time::Instant::now(),
            ovpn_checking: false,
            ovpn_downloading: false,
            ovpn_progress: None,
            ovpn_available: None,
            ovpn_installer_path: None,
            ovpn_message: None,
            ovpn_error: None,
            last_ovpn_check: std::time::Instant::now(),
            log_path: None,
            log_text: String::new(),
            log_size_bytes: 0,
            log_filter: String::new(),
            log_newest_bottom: true,
            log_live: false,
            last_log_poll: std::time::Instant::now(),
            ffmpeg_downloading: false,
            ffmpeg_progress: None,
            last_livetv_auto_refresh: std::time::Instant::now(),
            startup_livetv_checked: false,
            last_briefing_check: std::time::Instant::now(),
            startup_briefing_checked: false,
            plex_status: PlexStatus::default(),
            plex_loading: false,
            plex_token_input: addon_settings_cache
                .get("nightfeed.plex-control")
                .and_then(|m| m.get("plexToken"))
                .cloned()
                .unwrap_or_default(),
            plex_loaded_once: false,
            livetv_tab: LiveTvSubTab::Iptv,
            livetv_refreshing: false,
            livetv_search: String::new(),
            livetv_group: String::new(),
            livetv_only_enabled: false,
            livetv_page: 0,
            livetv_testing: HashSet::new(),
            livetv_test_results: HashMap::new(),
            livetv_epg_picker_for: None,
            livetv_epg_picker_query: String::new(),
            livetv_copied_tag: None,
            new_lib_ch_name: "Nightfeed Mix".into(),
            new_lib_ch_mode: "random-mix".into(),
            new_lib_ch_show_id: None,
            settings_section: SettingsSection::Library,
            import_backup_pending: None,
            portal_new_password: String::new(),
            ftp_testing: false,
            tg_testing: false,
            installed_addons,
            addon_catalog: Vec::new(),
            addon_catalog_loading: false,
            addon_settings_cache,
            toasts: Vec::new(),
            next_toast_id: 1,
            update_banner_dismissed: false,
            ovpn_banner_dismissed: false,
            kill_switch_banner_dismissed: false,
            bg_tx,
            bg_rx,
        }
    }

    fn persist(&mut self) {
        normalize_settings(&mut self.data.settings);
        self.vpn.sync_settings(&self.data.settings);
        self.live_tv.update_snapshot(
            self.data.settings.clone(),
            self.data.live_tv_lineup.clone(),
            self.data.shows.clone(),
            self.data.movies.clone(),
        );
        self.telegram.update_snapshot(
            self.data.settings.clone(),
            self.data.shows.clone(),
            self.data.movies.clone(),
            self.live_downloads.clone(),
            self.data.telegram_requests.clone(),
        );
        self.web_portal.update_snapshot(
            self.data.settings.clone(),
            self.data.shows.clone(),
            self.data.movies.clone(),
            self.data.telegram_requests.clone(),
        );
        self.mcp.update_snapshot(
            self.data.settings.clone(),
            self.data.shows.clone(),
            self.data.movies.clone(),
            self.live_downloads.clone(),
            self.data.telegram_requests.clone(),
        );
        // Serialize disk writes on the background persistence worker so the UI never blocks on HDD I/O
        let _ = self.save_tx.send(self.data.clone());
    }

    fn reload_logs_async(&self, ctx: &egui::Context) {
        let tx = self.bg_tx.clone();
        let c = ctx.clone();
        self.rt.spawn_blocking(move || {
            let (p, t, sz) = read_latest_log_tail_with_size(600);
            let _ = tx.send(BgEvent::LogsLoaded(p, t, sz));
            c.request_repaint();
        });
    }

    fn set_toast(&mut self, msg: impl Into<String>, is_err: bool) {
        let message = msg.into();
        let now = std::time::Instant::now();
        if let Some(last) = self.toasts.last() {
            if last.message == message && now.duration_since(last.created_at).as_secs() < 2 {
                return;
            }
        }
        let id = self.next_toast_id;
        self.next_toast_id = self.next_toast_id.wrapping_add(1);
        self.toasts.push(ToastEntry {
            id,
            message,
            is_err,
            created_at: now,
        });
        if self.toasts.len() > 4 {
            let excess = self.toasts.len() - 4;
            self.toasts.drain(0..excess);
        }
    }

    fn ensure_vpn_allows_torrents(&mut self) -> bool {
        if self.vpn.kill_switch_active() {
            self.set_toast(
                "VPN kill switch active — connect OpenVPN in Settings before downloading torrents",
                true,
            );
            return false;
        }
        true
    }

    fn launch_download_request(&mut self, req: StartDownloadRequest) -> bool {
        if !self.ensure_vpn_allows_torrents() {
            return false;
        }
        let hash = search::extract_info_hash(&req.magnet);
        if let Some((existing_id, existing_name, existing_status)) =
            self.engine.find_active_by_hash(&hash)
        {
            if existing_status == "paused" {
                self.engine.resume(&existing_id);
                self.set_toast(format!("Resumed existing download: {}", existing_name), false);
            } else {
                self.set_toast(format!("Already downloading: {}", existing_name), false);
            }
            return false;
        }
        let vpn_st = self.vpn.status();
        let bind_dev = vpn_st.bind_address.or(vpn_st.bind_device_name);
        self.engine
            .start_download(req, self.data.settings.clone(), bind_dev)
    }

    /// Synchronously flush current downloads & app state to `store.json` right before exiting
    /// (for app updates or window close) so no active/pending downloads are ever lost.
    fn flush_state_before_exit(&mut self) {
        let mut persistable: Vec<DownloadItem> = self
            .engine
            .list()
            .into_iter()
            .filter(|d| !matches!(d.status.as_str(), "done" | "error"))
            .collect();
        for pending in &self.pending_restore_downloads {
            if !persistable
                .iter()
                .any(|d| !d.info_hash.is_empty() && d.info_hash.eq_ignore_ascii_case(&pending.info_hash))
            {
                persistable.push(pending.clone());
            }
        }
        self.data.downloads = persistable;
        let _ = save_app_data(&self.data);
    }

    fn poll_engine(&mut self, ctx: &egui::Context) {
        let vpn_st = self.vpn.status();
        if self.vpn.kill_switch_active() {
            self.engine.pause_all_for_kill_switch();
        }
        // Rebuild the librqbit session and seamlessly re-attach active downloads whenever
        // OpenVPN soft-reconnects, changes IP, or refreshes its split-tunnel route so in-flight
        // transfers automatically resume on the new VPN IP instead of stalling in `state=paused`.
        if vpn_st.state == VpnConnectionState::Connected {
            let cur_key = (vpn_st.bind_address.clone(), self.vpn.reconnect_epoch());
            if cur_key != self.last_vpn_session_key {
                if self.last_vpn_session_key.0.is_some() || self.last_vpn_session_key.1 > 0 {
                    let bind_dev = vpn_st
                        .bind_address
                        .clone()
                        .or_else(|| vpn_st.bind_device_name.clone());
                    let ip_label = bind_dev.as_deref().unwrap_or("VPN");
                    self.engine.rebind_session(
                        self.data.settings.clone(),
                        bind_dev.clone(),
                        &format!("VPN refreshed on {} (epoch {})", ip_label, cur_key.1),
                    );
                }
                self.last_vpn_session_key = cur_key;
            }
        }
        if let Some(retry_at) = self.vpn_recovery_retry_at {
            if std::time::Instant::now() >= retry_at {
                self.vpn_recovery_retry_at = None;
                if self.data.settings.auto_download_enabled
                    && !self.vpn.kill_switch_active()
                    && !self.hunting
                {
                    append_log("hunt", "Running post-VPN-recovery auto-hunt retry");
                    self.start_auto_hunt_internal(ctx, true);
                }
            }
        }
        while let Ok(ev) = self.engine_rx.try_recv() {
            match ev {
                EngineEvent::Updated(list) => {
                    let prev_len = self.live_downloads.len();
                    let prev_statuses: Vec<(String, String)> = self
                        .live_downloads
                        .iter()
                        .map(|d| (d.id.clone(), d.status.clone()))
                        .collect();
                    self.live_downloads = list;
                    let mut persistable: Vec<DownloadItem> = self
                        .live_downloads
                        .iter()
                        .filter(|d| !matches!(d.status.as_str(), "done" | "error"))
                        .cloned()
                        .collect();
                    // Never clobber un-restored persisted downloads if an engine update fires
                    // before VPN finishes connecting on startup.
                    for pending in &self.pending_restore_downloads {
                        if !persistable.iter().any(|d| {
                            !d.info_hash.is_empty()
                                && d.info_hash.eq_ignore_ascii_case(&pending.info_hash)
                        }) {
                            persistable.push(pending.clone());
                        }
                    }
                    let state_changed = prev_len != self.live_downloads.len()
                        || prev_statuses
                            != self
                                .live_downloads
                                .iter()
                                .map(|d| (d.id.clone(), d.status.clone()))
                                .collect::<Vec<_>>();
                    self.data.downloads = persistable;
                    if state_changed || self.last_dl_persist.elapsed().as_secs() >= 15 {
                        self.last_dl_persist = std::time::Instant::now();
                        let _ = self.save_tx.send(self.data.clone());
                    }
                    self.telegram.update_snapshot(
                        self.data.settings.clone(),
                        self.data.shows.clone(),
                        self.data.movies.clone(),
                        self.live_downloads.clone(),
                        self.data.telegram_requests.clone(),
                    );
                    self.mcp.update_snapshot(
                        self.data.settings.clone(),
                        self.data.shows.clone(),
                        self.data.movies.clone(),
                        self.live_downloads.clone(),
                        self.data.telegram_requests.clone(),
                    );
                }
                EngineEvent::Completed {
                    item,
                    dest_path,
                    probed_resolution,
                } => {
                    if item.kind.as_deref() == Some("movie") {
                        if let Some(mid) = item.movie_id {
                            if let Some(m) = self.data.movies.iter_mut().find(|x| x.tmdb_id == mid) {
                                m.status = "downloaded".into();
                                m.local_path = Some(dest_path.clone());
                                if let Some(ref res) = probed_resolution {
                                    let existing_rank =
                                        search::resolution_rank(m.downloaded_resolution.as_deref());
                                    let new_rank = search::resolution_rank(Some(res.as_str()));
                                    if new_rank >= existing_rank || m.downloaded_resolution.is_none() {
                                        m.downloaded_resolution = Some(res.clone());
                                    }
                                }
                            }
                        }
                    } else if let Some(s) =
                        self.data.shows.iter_mut().find(|x| x.tmdb_id == item.show_id)
                    {
                        if let Some(ref res) = probed_resolution {
                            self.data.episode_resolutions.insert(
                                episode_key(item.show_id, item.season_number, item.episode_number),
                                res.clone(),
                            );
                            for se in &mut s.seasons {
                                if se.season_number == item.season_number {
                                    if let Some(ep) = se
                                        .episodes
                                        .iter_mut()
                                        .find(|e| e.episode_number == item.episode_number)
                                    {
                                        ep.downloaded_resolution = Some(res.clone());
                                    }
                                }
                            }
                        }
                        refresh_show_local_statuses(
                            s,
                            &self.data.settings,
                            &self.data.episode_overrides,
                        );
                    }
                    // Record completion in shared Electron/Rust `downloadHistory` (capped at 400 entries)
                    let hist_entry = serde_json::json!({
                        "at": Utc::now().to_rfc3339(),
                        "title": item.name,
                        "kind": item.kind.as_deref().unwrap_or("episode"),
                        "showId": item.show_id,
                        "movieId": item.movie_id,
                        "season": item.season_number,
                        "episode": item.episode_number,
                        "resolution": probed_resolution,
                    });
                    let hist_arr = self
                        .data
                        .extra
                        .entry("downloadHistory".to_string())
                        .or_insert_with(|| serde_json::Value::Array(Vec::new()));
                    if let Some(arr) = hist_arr.as_array_mut() {
                        arr.push(hist_entry);
                        if arr.len() > 400 {
                            let excess = arr.len() - 400;
                            arr.drain(0..excess);
                        }
                    }
                    self.data.downloads.retain(|d| d.id != item.id);
                    self.persist();
                    self.set_toast(format!("Downloaded: {}", item.name), false);

                    // Optional FTP auto-upload (non-blocking, matches Electron behavior)
                    if self.data.settings.ftp_enabled && !dest_path.trim().is_empty() {
                        let s = self.data.settings.clone();
                        let lp = dest_path.clone();
                        let tx = self.bg_tx.clone();
                        let c = ctx.clone();
                        self.rt.spawn(async move {
                            let res = ftp::upload_finished_file(&s, &lp)
                                .await
                                .map_err(|e| e.to_string());
                            let _ = tx.send(BgEvent::FtpUploadDone(res));
                            c.request_repaint();
                        });
                    }
                }
                EngineEvent::VpnEgressFailed { bind, reason } => {
                    self.vpn
                        .recover_stale_tunnel(&format!("egress failed on {}: {}", bind, reason));
                    self.vpn_recovery_retry_at =
                        Some(std::time::Instant::now() + std::time::Duration::from_secs(20));
                    self.set_toast(
                        "VPN tunnel stalled — refreshing route & reconnecting…",
                        true,
                    );
                }
                EngineEvent::Rejected {
                    item,
                    reason,
                    candidates,
                    tried_hashes,
                    target,
                    quality,
                    burn_hash,
                } => {
                    if !burn_hash {
                        // Do not blacklist this torrent or cascade through remaining candidates
                        // while the VPN tunnel is recovering — the 20s post-recovery retry will
                        // re-queue it cleanly with a fresh session.
                        continue;
                    }
                    let tkey = match &target {
                        DownloadTarget::Episode {
                            show,
                            season,
                            episode,
                            ..
                        } => tried_episode_key(show.tmdb_id, *season, *episode),
                        DownloadTarget::Movie { movie, .. } => tried_movie_key(movie.tmdb_id),
                    };
                    let entry = self.data.tried_torrents.entry(tkey).or_default();
                    for h in &tried_hashes {
                        if !h.is_empty() && !entry.contains(h) {
                            entry.push(h.clone());
                        }
                    }
                    if entry.len() > 120 {
                        let excess = entry.len() - 120;
                        entry.drain(0..excess);
                    }
                    let tried_set: HashSet<String> =
                        entry.iter().map(|h| h.to_ascii_lowercase()).collect();
                    let next_tried = entry.clone();
                    self.persist();

                    // Stop retrying immediately if user marked this episode Ignored
                    let ignored_now = match &target {
                        DownloadTarget::Episode {
                            show,
                            season,
                            episode,
                            ..
                        } => {
                            let ek = episode_key(show.tmdb_id, *season, *episode);
                            self.data.episode_overrides.get(&ek).map(|s| s.as_str())
                                == Some("ignored")
                        }
                        DownloadTarget::Movie { .. } => false,
                    };
                    if ignored_now {
                        continue;
                    }

                    if let Some(next) = pick_next_candidate(&candidates, &tried_set, &item.magnet) {
                        self.set_toast(
                            format!("Skipped ({}) — trying next: {}", reason, next.title.as_deref().unwrap_or(&next.magnet)),
                            false,
                        );
                        self.launch_download_request(StartDownloadRequest {
                            magnet: next.magnet,
                            target,
                            quality,
                            candidates,
                            tried_hashes: next_tried,
                            resume_work_dir: None,
                            torrent_bytes: None,
                            source_torrent_file: None,
                        });
                    } else {
                        self.set_toast(
                            format!("Skipped {}: {} (no more candidates)", item.name, reason),
                            true,
                        );
                    }
                }
            }
            ctx.request_repaint();
        }
    }

    fn poll_bg(&mut self, ctx: &egui::Context) {
        while let Ok(ev) = self.bg_rx.try_recv() {
            match ev {
                BgEvent::TvSearchDone(res) => {
                    self.tv_searching = false;
                    match res {
                        Ok(list) => self.tv_search_results = list,
                        Err(e) => self.set_toast(format!("TVMaze search failed: {}", e), true),
                    }
                }
                BgEvent::ShowFetched {
                    show,
                    select_after,
                    policy,
                } => match show {
                    Ok(mut s) => {
                        let existed = self.data.shows.iter().any(|x| x.tmdb_id == s.tmdb_id);
                        if let Some(existing) = self.data.shows.iter().find(|x| x.tmdb_id == s.tmdb_id) {
                            preserve_show_state_on_refresh(existing, &mut s);
                        }
                        refresh_show_local_statuses(
                            &mut s,
                            &self.data.settings,
                            &self.data.episode_overrides,
                        );
                        // Backfill tvshow.nfo for existing show folder off the UI thread (matches Electron)
                        {
                            let s_nfo = s.clone();
                            let settings_nfo = self.data.settings.clone();
                            self.rt.spawn_blocking(move || {
                                let _ = nfo::ensure_tvshow_nfo(&s_nfo, &settings_nfo);
                            });
                        }
                        let id = s.tmdb_id;
                        let name = s.name.clone();
                        if policy == AddShowPolicy::Future {
                            let mut ignored_count = 0usize;
                            for season in &s.seasons {
                                for ep in &season.episodes {
                                    if ep.status == "missing" || ep.status == "aired" {
                                        self.data.episode_overrides.insert(
                                            episode_key(id, ep.season_number, ep.episode_number),
                                            "ignored".into(),
                                        );
                                        ignored_count += 1;
                                    }
                                }
                            }
                            if ignored_count > 0 {
                                refresh_show_local_statuses(
                                    &mut s,
                                    &self.data.settings,
                                    &self.data.episode_overrides,
                                );
                            }
                        }
                        if let Some(pos) = self.data.shows.iter().position(|x| x.tmdb_id == id) {
                            self.data.shows[pos] = s;
                        } else {
                            self.data.shows.push(s);
                        }
                        self.data
                            .shows
                            .sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
                        self.persist();
                        let toast_msg = match policy {
                            AddShowPolicy::All => {
                                format!("Added {} — queuing missing episodes…", name)
                            }
                            AddShowPolicy::Future => {
                                format!("Added {} (only future episodes)", name)
                            }
                            AddShowPolicy::Manual => {
                                if existed {
                                    format!("Updated show: {}", name)
                                } else {
                                    format!("Added show: {}", name)
                                }
                            }
                        };
                        self.set_toast(toast_msg, false);
                        if select_after {
                            self.selected_show_id = Some(id);
                            self.selected_season = self
                                .data
                                .shows
                                .iter()
                                .find(|x| x.tmdb_id == id)
                                .and_then(|x| x.seasons.last().map(|se| se.season_number));
                        }
                        if policy == AddShowPolicy::All {
                            self.start_auto_hunt_for_show(ctx, id);
                        }
                    }
                    Err(e) => self.set_toast(format!("Failed to fetch show: {}", e), true),
                },
                BgEvent::MovieSearchDone(res) => {
                    self.movie_searching = false;
                    match res {
                        Ok(list) => self.movie_search_results = list,
                        Err(e) => self.set_toast(format!("IMDb search failed: {}", e), true),
                    }
                }
                BgEvent::MovieFetched {
                    movie,
                    select_after,
                } => match movie {
                    Ok(mut m) => {
                        if let Some(existing) = self.data.movies.iter().find(|x| x.tmdb_id == m.tmdb_id) {
                            m.preferred_resolution = existing.preferred_resolution.clone();
                            m.library_path = existing.library_path.clone();
                            m.monitored = existing.monitored;
                            m.added_at = existing.added_at.clone();
                            m.local_path = existing.local_path.clone();
                        }
                        if let Some(lp) = find_local_movie(&m, &self.data.settings) {
                            m.local_path = Some(lp);
                            m.status = "downloaded".into();
                        } else if m.status.is_empty() {
                            m.status = "missing".into();
                        }
                        let id = m.tmdb_id;
                        let title = m.title.clone();
                        if let Some(pos) = self.data.movies.iter().position(|x| x.tmdb_id == id) {
                            self.data.movies[pos] = m;
                        } else {
                            self.data.movies.push(m);
                        }
                        self.data
                            .movies
                            .sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()));
                        self.persist();
                        self.set_toast(format!("Updated movie: {}", title), false);
                        if select_after {
                            self.selected_movie_id = Some(id);
                        }
                    }
                    Err(e) => self.set_toast(format!("Failed to fetch movie: {}", e), true),
                },
                BgEvent::RefreshAllProgress {
                    done,
                    total,
                    updated,
                } => {
                    self.refresh_progress = (done, total);
                    if let Some(s) = updated {
                        if let Some(pos) = self.data.shows.iter().position(|x| x.tmdb_id == s.tmdb_id) {
                            self.data.shows[pos] = s;
                        }
                    }
                }
                BgEvent::RefreshAllDone => {
                    self.refreshing_all = false;
                    self.persist();
                    if !self.refresh_was_quiet {
                        self.set_toast("Finished refreshing library", false);
                    }
                    // Match Electron: automatically run auto-hunt after library refresh completes
                    if self.data.settings.auto_download_enabled
                        && !self.vpn.kill_switch_active()
                        && !self.hunting
                    {
                        self.start_auto_hunt_internal(ctx, true);
                    }
                }
                BgEvent::TorrentSearchDone {
                    results,
                    auto_start_best,
                } => {
                    self.torrent_searching = false;
                    if auto_start_best {
                        if let Some(ctx_info) = self.torrent_search_ctx.take() {
                            self.start_best_from_results(ctx_info, &results);
                        }
                    } else {
                        self.torrent_results = results;
                    }
                }
                BgEvent::LocalStatusesRefreshed {
                    shows,
                    movies,
                    summary,
                    notify,
                } => {
                    self.scanning_disks = false;
                    // Merge refreshed local paths/statuses into live shows & movies without losing any newly added items.
                    let mut changed = false;
                    let show_map: HashMap<i64, Show> =
                        shows.into_iter().map(|s| (s.tmdb_id, s)).collect();
                    for s in &mut self.data.shows {
                        if let Some(updated) = show_map.get(&s.tmdb_id) {
                            let same = s.seasons.len() == updated.seasons.len()
                                && s.seasons.iter().zip(updated.seasons.iter()).all(|(a, b)| {
                                    a.episodes.len() == b.episodes.len()
                                        && a.episodes.iter().zip(b.episodes.iter()).all(|(ea, eb)| {
                                            ea.status == eb.status && ea.local_path == eb.local_path
                                        })
                                });
                            if !same {
                                s.seasons = updated.seasons.clone();
                                changed = true;
                            }
                        }
                    }
                    let movie_map: HashMap<i64, Movie> =
                        movies.into_iter().map(|m| (m.tmdb_id, m)).collect();
                    for m in &mut self.data.movies {
                        if let Some(updated) = movie_map.get(&m.tmdb_id) {
                            if m.status != updated.status || m.local_path != updated.local_path {
                                m.local_path = updated.local_path.clone();
                                m.status = updated.status.clone();
                                changed = true;
                            }
                        }
                    }
                    if changed {
                        self.persist();
                    }
                    if notify {
                        self.set_toast(
                            format!(
                                "Disk scan complete: {}/{} episodes ({} TV root(s)), {}/{} movies",
                                summary.episodes_downloaded,
                                summary.episodes_total,
                                summary.tv_roots_mounted,
                                summary.movies_downloaded,
                                summary.movies_total,
                            ),
                            false,
                        );
                    }
                }
                BgEvent::HuntPlanned(intents) => {
                    self.hunting = false;
                    let quiet = self.hunt_was_quiet;
                    if intents.is_empty() {
                        if !quiet {
                            self.set_toast(
                                "Auto-hunt complete: no new matching torrents found",
                                false,
                            );
                        }
                    } else {
                        let count = intents.len();
                        for req in intents {
                            self.launch_download_request(req);
                        }
                        self.set_toast(format!("Auto-hunt started {} download(s)", count), false);
                        if !quiet {
                            self.tab = Tab::Downloads;
                        }
                    }
                }
                BgEvent::UpdateChecked { res, quiet } => {
                    self.update_checking = false;
                    match res {
                        Ok(UpdateCheckResult::UpToDate {
                            latest_version,
                            channel,
                        }) => {
                            self.update_available = None;
                            self.update_error = None;
                            if !quiet {
                                self.update_message = Some(format!(
                                    "Up to date (v{}, {} channel)",
                                    latest_version, channel
                                ));
                            }
                        }
                        Ok(UpdateCheckResult::Available(info)) => {
                            let same_already_ready = self
                                .update_downloaded_version
                                .as_deref()
                                .map(|v| v == info.version)
                                .unwrap_or(false)
                                && self.update_installer_path.is_some();
                            let is_new_ver = self
                                .update_available
                                .as_ref()
                                .map(|prev| prev.version != info.version)
                                .unwrap_or(true);
                            self.update_error = None;
                            if is_new_ver {
                                self.update_banner_dismissed = false;
                                self.update_installer_path = None;
                                self.update_downloaded_version = None;
                                self.update_progress = None;
                            }
                            if same_already_ready {
                                self.update_available = Some(info);
                            } else {
                                append_log(
                                    "updater",
                                    &format!(
                                        "Update available: v{} ({}) — downloading installer…",
                                        info.version, info.channel
                                    ),
                                );
                                self.update_message = Some(format!(
                                    "Version v{} ({}) found — downloading installer…",
                                    info.version, info.channel
                                ));
                                self.update_available = Some(info);
                                // Auto-download in background so the bottom-right card is ready to Restart & install (matches Electron)
                                if !self.update_downloading {
                                    self.download_update(ctx);
                                }
                            }
                        }
                        Err(e) => {
                            if !quiet {
                                self.update_error = Some(e.clone());
                                self.update_message = Some(e);
                            }
                        }
                    }
                }
                BgEvent::UpdateDownloadProgress(pct) => {
                    self.update_progress = Some(pct);
                    if let Some(ref info) = self.update_available {
                        self.update_message =
                            Some(format!("Downloading v{}… {}%", info.version, pct));
                    }
                }
                BgEvent::UpdateDownloaded(res) => {
                    self.update_downloading = false;
                    match res {
                        Ok(path) => {
                            self.update_progress = Some(100);
                            self.update_installer_path = Some(path);
                            self.update_downloaded_version =
                                self.update_available.as_ref().map(|i| i.version.clone());
                            self.update_error = None;
                            self.update_banner_dismissed = false;
                            if let Some(ref info) = self.update_available {
                                append_log(
                                    "updater",
                                    &format!("Update downloaded & verified: v{}", info.version),
                                );
                            }
                            self.update_message = Some(
                                "Installer verified (SHA-512) — click Restart & install".into(),
                            );
                        }
                        Err(e) => {
                            self.update_progress = None;
                            self.update_error = Some(e.clone());
                            self.update_message = Some(e);
                        }
                    }
                }
                BgEvent::LiveTvRefreshed(res) => {
                    self.livetv_refreshing = false;
                    match res {
                        Ok((channels, xmltv_opt)) => {
                            let count = channels.len();
                            self.data.live_tv_lineup = channels;
                            self.livetv_test_results.clear();
                            self.livetv_page = 0;
                            if let Some(xml) = xmltv_opt {
                                self.live_tv.set_xmltv(xml);
                            }
                            self.persist();
                            self.set_toast(format!("Live TV refreshed ({} channels)", count), false);
                        }
                        Err(e) => {
                            self.live_tv.set_last_error(Some(e.clone()));
                            self.set_toast(format!("Live TV refresh failed: {}", e), true);
                        }
                    }
                }
                BgEvent::LiveTvChannelTested { channel_id, result } => {
                    self.livetv_testing.remove(&channel_id);
                    self.livetv_test_results.insert(channel_id, result);
                }
                BgEvent::TelegramTestDone(res) => {
                    self.tg_testing = false;
                    match res {
                        Ok(()) => self.set_toast("Telegram test message sent!", false),
                        Err(e) => self.set_toast(format!("Telegram test failed: {}", e), true),
                    }
                }
                BgEvent::FtpTestDone(res) => {
                    self.ftp_testing = false;
                    match res {
                        Ok(msg) => self.set_toast(msg, false),
                        Err(e) => self.set_toast(format!("FTP test failed: {}", e), true),
                    }
                }
                BgEvent::FtpUploadDone(res) => match res {
                    Ok(msg) if !msg.is_empty() => {
                        append_log("ftp", &msg);
                        self.set_toast(msg, false);
                    }
                    Ok(_) => {}
                    Err(e) => {
                        append_log("ftp", &format!("FTP upload failed: {}", e));
                        self.set_toast(format!("FTP upload failed: {}", e), true);
                    }
                },
                BgEvent::AddonCatalogLoaded(res) => {
                    self.addon_catalog_loading = false;
                    match res {
                        Ok(list) => self.addon_catalog = list,
                        Err(e) => self.set_toast(format!("Addon catalog fetch failed: {}", e), true),
                    }
                }
                BgEvent::OpenVpnUpdateChecked(res) => {
                    self.ovpn_checking = false;
                    match res {
                        Ok(OpenVpnUpdateCheck::UpToDate { installed, latest }) => {
                            self.ovpn_available = None;
                            self.ovpn_installer_path = None;
                            self.ovpn_error = None;
                            self.ovpn_message = Some(format!(
                                "OpenVPN is up to date (v{}, latest v{})",
                                installed, latest
                            ));
                        }
                        Ok(OpenVpnUpdateCheck::UpdateAvailable { installed, latest }) => {
                            self.ovpn_error = None;
                            self.ovpn_banner_dismissed = false;
                            self.ovpn_message = Some(format!(
                                "New OpenVPN v{} ({}) available (installed: v{})",
                                latest.version, latest.revision, installed
                            ));
                            self.ovpn_available = Some(latest);
                        }
                        Ok(OpenVpnUpdateCheck::NotInstalled { latest }) => {
                            self.ovpn_error = None;
                            self.ovpn_message = Some(format!(
                                "OpenVPN not installed — official v{} ({}) available to download",
                                latest.version, latest.revision
                            ));
                            self.ovpn_available = Some(latest);
                        }
                        Err(e) => {
                            self.ovpn_error = Some(e.clone());
                            self.ovpn_message = Some(format!("OpenVPN update check failed: {}", e));
                        }
                    }
                }
                BgEvent::OpenVpnDownloadProgress(pct) => {
                    self.ovpn_progress = Some(pct);
                    if let Some(ref info) = self.ovpn_available {
                        self.ovpn_message = Some(format!(
                            "Downloading OpenVPN v{}… {}%",
                            info.version, pct
                        ));
                    }
                }
                BgEvent::OpenVpnDownloaded(res) => {
                    self.ovpn_downloading = false;
                    match res {
                        Ok(path) => {
                            self.ovpn_progress = Some(100);
                            self.ovpn_installer_path = Some(path);
                            self.ovpn_error = None;
                            self.ovpn_banner_dismissed = false;
                            self.ovpn_message = Some(
                                "OpenVPN MSI downloaded & verified — click Install OpenVPN to run setup"
                                    .into(),
                            );
                        }
                        Err(e) => {
                            self.ovpn_progress = None;
                            self.ovpn_error = Some(e.clone());
                            self.ovpn_message = Some(format!("OpenVPN download failed: {}", e));
                        }
                    }
                }
                BgEvent::SaveFailed(e) => {
                    self.set_toast(format!("Save failed: {}", e), true);
                }
                BgEvent::OpenVpnRedetected { found, version } => {
                    let msg = match version {
                        Some(v) => format!("Detected OpenVPN v{}", v),
                        None if found => "Detected OpenVPN".into(),
                        None => "OpenVPN not found on this PC".into(),
                    };
                    self.set_toast(msg, !found);
                }
                BgEvent::LogsLoaded(p, t, sz) => {
                    self.log_path = p;
                    self.log_text = t;
                    self.log_size_bytes = sz;
                }
                BgEvent::FolderScanProgress(msg) => {
                    self.scan_progress_msg = msg;
                }
                BgEvent::FolderScanPreviewReady(preview) => {
                    self.scan_running = false;
                    self.scan_progress_msg.clear();
                    self.scan_preview = Some(preview);
                }
                BgEvent::FolderScanImportDone(outcome) => {
                    self.scan_importing = false;
                    self.scan_progress_msg.clear();
                    for (k, v) in &outcome.new_overrides {
                        self.data.episode_overrides.insert(k.clone(), v.clone());
                    }
                    for s in &outcome.added_shows {
                        if let Some(pos) =
                            self.data.shows.iter().position(|x| x.tmdb_id == s.tmdb_id)
                        {
                            self.data.shows[pos] = s.clone();
                        } else {
                            self.data.shows.push(s.clone());
                        }
                    }
                    for m in &outcome.added_movies {
                        if let Some(pos) =
                            self.data.movies.iter().position(|x| x.tmdb_id == m.tmdb_id)
                        {
                            self.data.movies[pos] = m.clone();
                        } else {
                            self.data.movies.push(m.clone());
                        }
                    }
                    self.data
                        .shows
                        .sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
                    self.data
                        .movies
                        .sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()));
                    let added_cnt = outcome.added_shows.len() + outcome.added_movies.len();
                    if added_cnt > 0 {
                        self.persist();
                    }
                    self.set_toast(
                        format!(
                            "Imported {} item(s) ({} failed)",
                            added_cnt, outcome.failed
                        ),
                        outcome.failed > 0 && added_cnt == 0,
                    );
                    self.scan_import_result = Some(outcome);
                }
                BgEvent::ManualTorrentResolved(res) => {
                    self.manual_torrent_busy = false;
                    match res {
                        Ok((parsed, opt_show, opt_movie)) => {
                            self.manual_torrent_error = None;
                            if let Some(show) = opt_show {
                                if !self.data.shows.iter().any(|s| s.tmdb_id == show.tmdb_id) {
                                    self.data.shows.push(show.clone());
                                    self.data.shows.sort_by(|a, b| {
                                        a.name.to_lowercase().cmp(&b.name.to_lowercase())
                                    });
                                    self.persist();
                                }
                                let root = self
                                    .data
                                    .settings
                                    .library_roots
                                    .first()
                                    .cloned()
                                    .unwrap_or_else(|| self.data.settings.library_root.clone());
                                if root.trim().is_empty() {
                                    self.manual_torrent_error =
                                        Some("Set a TV folder in Settings first".into());
                                } else {
                                    let sn = parsed.season.unwrap_or(1);
                                    let en = parsed.episode.unwrap_or(1);
                                    let ep_title = show
                                        .seasons
                                        .iter()
                                        .find(|s| s.season_number == sn)
                                        .and_then(|s| {
                                            s.episodes.iter().find(|e| e.episode_number == en)
                                        })
                                        .map(|e| e.name.clone())
                                        .unwrap_or_else(|| format!("Episode {}", en));
                                    let quality = QualityRules::for_episode(
                                        &self.data.settings,
                                        Some(&show),
                                    )
                                    .manual_override();
                                    let started = self.launch_download_request(StartDownloadRequest {
                                        magnet: parsed.magnet,
                                        target: DownloadTarget::Episode {
                                            show,
                                            season: sn,
                                            episode: en,
                                            episode_title: ep_title,
                                            library_root: root,
                                        },
                                        quality,
                                        candidates: Vec::new(),
                                        tried_hashes: Vec::new(),
                                        resume_work_dir: None,
                                        torrent_bytes: parsed.torrent_bytes,
                                        source_torrent_file: parsed.source_torrent_file,
                                    });
                                    self.manual_magnet_input.clear();
                                    self.manual_title_override.clear();
                                    self.manual_season_override.clear();
                                    self.manual_episode_override.clear();
                                    self.manual_year_override.clear();
                                    self.manual_media_kind = ManualMediaKind::Auto;
                                    if started {
                                        self.set_toast(
                                            format!(
                                                "Started manual TV download: {} S{:02}E{:02}",
                                                parsed.display_name, sn, en
                                            ),
                                            false,
                                        );
                                    }
                                }
                            } else if let Some(movie) = opt_movie {
                                if !self.data.movies.iter().any(|m| m.tmdb_id == movie.tmdb_id) {
                                    self.data.movies.push(movie.clone());
                                    self.data.movies.sort_by(|a, b| {
                                        a.title.to_lowercase().cmp(&b.title.to_lowercase())
                                    });
                                    self.persist();
                                }
                                let root = self
                                    .data
                                    .settings
                                    .movie_library_roots
                                    .first()
                                    .cloned()
                                    .unwrap_or_else(|| {
                                        self.data.settings.movie_library_root.clone()
                                    });
                                if root.trim().is_empty() {
                                    self.manual_torrent_error =
                                        Some("Set a Movie folder in Settings first".into());
                                } else {
                                    let quality = QualityRules::for_movie(
                                        &self.data.settings,
                                        Some(&movie),
                                    )
                                    .manual_override();
                                    let started = self.launch_download_request(StartDownloadRequest {
                                        magnet: parsed.magnet,
                                        target: DownloadTarget::Movie {
                                            movie,
                                            movie_root: root,
                                        },
                                        quality,
                                        candidates: Vec::new(),
                                        tried_hashes: Vec::new(),
                                        resume_work_dir: None,
                                        torrent_bytes: parsed.torrent_bytes,
                                        source_torrent_file: parsed.source_torrent_file,
                                    });
                                    self.manual_magnet_input.clear();
                                    self.manual_title_override.clear();
                                    self.manual_season_override.clear();
                                    self.manual_episode_override.clear();
                                    self.manual_year_override.clear();
                                    self.manual_media_kind = ManualMediaKind::Auto;
                                    if started {
                                        self.set_toast(
                                            format!("Started manual Movie download: {}", parsed.display_name),
                                            false,
                                        );
                                    }
                                }
                            } else {
                                self.manual_torrent_error = Some(format!(
                                    "Could not match '{}' to a TV show or Movie on TVMaze/IMDb",
                                    parsed.parsed_title
                                ));
                            }
                        }
                        Err(e) => {
                            self.manual_torrent_error = Some(e);
                        }
                    }
                }
                BgEvent::TrailerFetched(res) => match res {
                    Ok(url) => {
                        if let Err(e) = open::that(&url) {
                            self.set_toast(format!("Could not open trailer: {}", e), true);
                        } else {
                            self.set_toast("Opened trailer", false);
                        }
                    }
                    Err(e) => self.set_toast(format!("Trailer lookup failed: {}", e), true),
                },
                BgEvent::FfmpegDownloadProgress(pct) => {
                    self.ffmpeg_progress = Some(pct);
                }
                BgEvent::FfmpegInstalled(res) => {
                    self.ffmpeg_downloading = false;
                    self.ffmpeg_progress = None;
                    match res {
                        Ok(path) => {
                            self.data.settings.live_tv_ffmpeg_path =
                                path.to_string_lossy().to_string();
                            self.persist();
                            self.set_toast(
                                format!("FFmpeg installed ({})", path.display()),
                                false,
                            );
                        }
                        Err(e) => {
                            self.set_toast(format!("FFmpeg install failed: {}", e), true);
                        }
                    }
                }
                BgEvent::PlexStatusLoaded(st) => {
                    self.plex_loading = false;
                    self.plex_status = st;
                }
                BgEvent::PlexActionDone(res) => match res {
                    Ok(msg) => {
                        self.set_toast(msg, false);
                        self.refresh_plex_status(ctx);
                    }
                    Err(e) => self.set_toast(e, true),
                },
                BgEvent::StagingCleaned {
                    removed,
                    bytes_freed,
                    quiet,
                } => {
                    if !quiet {
                        if removed > 0 {
                            self.set_toast(
                                format!(
                                    "Cleaned {} orphaned staging folder(s) (freed {})",
                                    removed,
                                    fmt_bytes(bytes_freed)
                                ),
                                false,
                            );
                        } else {
                            self.set_toast("Staging folder is already clean", false);
                        }
                    }
                }
            }
            ctx.request_repaint();
        }
    }

    fn poll_services(&mut self, ctx: &egui::Context) {
        while let Ok(ev) = self.tg_rx.try_recv() {
            match ev {
                TelegramEvent::NewRequest(req) => {
                    let title = req.title.clone();
                    self.data.telegram_requests.push(req);
                    self.persist();
                    self.set_toast(format!("New Telegram request: {}", title), false);
                }
                TelegramEvent::ResolveRequest {
                    id,
                    action,
                    by_chat_id,
                } => {
                    self.resolve_request_by_id(ctx, &id, &action, Some(by_chat_id));
                }
                TelegramEvent::AddShow { tmdb_id, .. } => {
                    self.fetch_show(ctx, tmdb_id, false);
                }
                TelegramEvent::AddMovie { imdb_id, .. } => {
                    if let Ok(mid) = imdb_id.trim_start_matches("tt").parse::<i64>() {
                        self.fetch_movie(ctx, mid, None, None, None, false);
                    }
                }
                TelegramEvent::CheckNow { .. } => {
                    if !self.data.shows.is_empty() {
                        self.start_refresh_all_internal(ctx, true);
                    } else {
                        self.start_auto_hunt_internal(ctx, true);
                    }
                }
                TelegramEvent::PauseDownloads { id, chat_id } => {
                    let count = if let Some(target_id) = id {
                        self.engine.pause(&target_id);
                        1usize
                    } else {
                        let active: Vec<String> = self
                            .live_downloads
                            .iter()
                            .filter(|d| matches!(d.status.as_str(), "downloading" | "queued"))
                            .map(|d| d.id.clone())
                            .collect();
                        let n = active.len();
                        for did in active {
                            self.engine.pause(&did);
                        }
                        n
                    };
                    let settings = self.data.settings.clone();
                    let msg = if count == 0 {
                        "No active downloads to pause.".to_string()
                    } else {
                        format!("Paused {} download(s).", count)
                    };
                    self.rt.spawn(async move {
                        telegram::notify_chat_text(&settings, chat_id, &msg, None).await;
                    });
                }
                TelegramEvent::ResumeDownloads { id, chat_id } => {
                    let msg = if self.vpn.kill_switch_active() {
                        "Cannot resume: VPN kill switch is active. Connect OpenVPN first (/vpn connect).".to_string()
                    } else if let Some(target_id) = id {
                        self.engine.resume(&target_id);
                        "Resumed download.".to_string()
                    } else {
                        let paused: Vec<String> = self
                            .live_downloads
                            .iter()
                            .filter(|d| d.status == "paused")
                            .map(|d| d.id.clone())
                            .collect();
                        let n = paused.len();
                        for did in paused {
                            self.engine.resume(&did);
                        }
                        if n == 0 {
                            "No paused downloads to resume.".to_string()
                        } else {
                            format!("Resumed {} download(s).", n)
                        }
                    };
                    let settings = self.data.settings.clone();
                    self.rt.spawn(async move {
                        telegram::notify_chat_text(&settings, chat_id, &msg, None).await;
                    });
                }
                TelegramEvent::VpnCommand { action, chat_id } => {
                    let msg = match action.as_str() {
                        "connect" | "on" | "start" => {
                            self.vpn.connect(self.data.settings.clone());
                            "Connecting OpenVPN…".to_string()
                        }
                        "disconnect" | "off" | "stop" => {
                            self.vpn.disconnect_async();
                            "Disconnecting OpenVPN…".to_string()
                        }
                        _ => {
                            let st = self.vpn.status();
                            format!(
                                "VPN: {:?}\nIP: {}\nAdapter: {}\nKill switch: {}\nMessage: {}",
                                st.state,
                                st.bind_address.as_deref().unwrap_or("—"),
                                st.bind_device_name.as_deref().unwrap_or("—"),
                                if st.kill_switch { "ACTIVE (torrents blocked)" } else { "off" },
                                st.message
                            )
                        }
                    };
                    let settings = self.data.settings.clone();
                    self.rt.spawn(async move {
                        telegram::notify_chat_text(&settings, chat_id, &msg, None).await;
                    });
                }
            }
            ctx.request_repaint();
        }
        while let Ok(ev) = self.portal_rx.try_recv() {
            match ev {
                PortalEvent::NewRequest(req) => {
                    let title = req.title.clone();
                    let s = self.data.settings.clone();
                    let req_clone = req.clone();
                    self.data.telegram_requests.push(req);
                    self.persist();
                    self.set_toast(format!("New web portal request: {}", title), false);
                    if s.telegram_enabled && !s.telegram_bot_token.trim().is_empty() {
                        self.rt.spawn(async move {
                            telegram::notify_admins_request(&s, &req_clone).await;
                        });
                    }
                }
                PortalEvent::ResolveRequest { id, action } => {
                    self.resolve_request_by_id(ctx, &id, &action, None);
                }
            }
            ctx.request_repaint();
        }
        while let Ok(ev) = self.mcp_rx.try_recv() {
            match ev {
                McpEvent::AddShow { maze_id } => {
                    self.fetch_show(ctx, maze_id, false);
                }
                McpEvent::RemoveShow { maze_id } => {
                    self.data.shows.retain(|s| s.tmdb_id != maze_id);
                    if self.selected_show_id == Some(maze_id) {
                        self.selected_show_id = None;
                    }
                    self.persist();
                }
                McpEvent::SetEpisodeStatus {
                    maze_id,
                    season,
                    episode,
                    status,
                } => {
                    let key = episode_key(maze_id, season, episode);
                    self.data.episode_overrides.insert(key, status);
                    if let Some(s) = self.data.shows.iter_mut().find(|x| x.tmdb_id == maze_id) {
                        refresh_show_local_statuses(
                            s,
                            &self.data.settings,
                            &self.data.episode_overrides,
                        );
                    }
                    self.persist();
                }
                McpEvent::DownloadEpisode {
                    maze_id,
                    season,
                    episode,
                    magnet,
                    ignore_min_size,
                } => {
                    if let Some(show) = self.data.shows.iter().find(|s| s.tmdb_id == maze_id).cloned()
                    {
                        let ep_title = show
                            .seasons
                            .iter()
                            .find(|s| s.season_number == season)
                            .and_then(|s| s.episodes.iter().find(|e| e.episode_number == episode))
                            .map(|e| e.name.clone())
                            .unwrap_or_default();
                        if let Some(mag) = magnet {
                            let root = self
                                .data
                                .settings
                                .library_roots
                                .first()
                                .cloned()
                                .unwrap_or_else(|| self.data.settings.library_root.clone());
                            if !root.trim().is_empty() {
                                let mut quality =
                                    QualityRules::for_episode(&self.data.settings, Some(&show));
                                if ignore_min_size {
                                    quality = quality.manual_override();
                                }
                                self.launch_download_request(StartDownloadRequest {
                                    magnet: mag,
                                    target: DownloadTarget::Episode {
                                        show,
                                        season,
                                        episode,
                                        episode_title: ep_title,
                                        library_root: root,
                                    },
                                    quality,
                                    candidates: Vec::new(),
                                    tried_hashes: Vec::new(),
                                    resume_work_dir: None,
                                    torrent_bytes: None,
                                    source_torrent_file: None,
                                });
                            }
                        } else {
                            self.open_episode_torrent_search(
                                ctx, show, season, episode, ep_title, true,
                            );
                        }
                    }
                }
                McpEvent::AddMovie { movie_id } => {
                    self.fetch_movie(ctx, movie_id, None, None, None, false);
                }
                McpEvent::RemoveMovie { movie_id } => {
                    self.data.movies.retain(|m| m.tmdb_id != movie_id);
                    if self.selected_movie_id == Some(movie_id) {
                        self.selected_movie_id = None;
                    }
                    self.persist();
                }
                McpEvent::DownloadMovie {
                    movie_id,
                    magnet,
                    ignore_min_size,
                } => {
                    if let Some(movie) = self
                        .data
                        .movies
                        .iter()
                        .find(|m| m.tmdb_id == movie_id)
                        .cloned()
                    {
                        if let Some(mag) = magnet {
                            let root = self
                                .data
                                .settings
                                .movie_library_roots
                                .first()
                                .cloned()
                                .unwrap_or_else(|| self.data.settings.movie_library_root.clone());
                            if !root.trim().is_empty() {
                                let mut quality =
                                    QualityRules::for_movie(&self.data.settings, Some(&movie));
                                if ignore_min_size {
                                    quality = quality.manual_override();
                                }
                                self.launch_download_request(StartDownloadRequest {
                                    magnet: mag,
                                    target: DownloadTarget::Movie {
                                        movie,
                                        movie_root: root,
                                    },
                                    quality,
                                    candidates: Vec::new(),
                                    tried_hashes: Vec::new(),
                                    resume_work_dir: None,
                                    torrent_bytes: None,
                                    source_torrent_file: None,
                                });
                            }
                        } else {
                            self.open_movie_torrent_search(ctx, movie, true);
                        }
                    }
                }
                McpEvent::PauseDownload { id } => self.engine.pause(&id),
                McpEvent::ResumeDownload { id } => self.engine.resume(&id),
                McpEvent::CancelDownload { id } => self.engine.cancel(&id),
                McpEvent::ResolveRequest { id, action } => {
                    self.resolve_request_by_id(ctx, &id, &action, None);
                }
                McpEvent::RefreshShow { maze_id } => {
                    self.fetch_show(ctx, maze_id, false);
                }
                McpEvent::RefreshMovie { movie_id } => {
                    if let Some(m) = self
                        .data
                        .movies
                        .iter()
                        .find(|x| x.tmdb_id == movie_id)
                        .cloned()
                    {
                        self.fetch_movie(
                            ctx,
                            m.tmdb_id,
                            Some(m.title),
                            m.poster_path,
                            m.release_year,
                            false,
                        );
                    }
                }
            }
            ctx.request_repaint();
        }
    }

    fn resolve_request_by_id(
        &mut self,
        ctx: &egui::Context,
        id: &str,
        action: &str,
        by_chat_id: Option<i64>,
    ) {
        let Some(pos) = self.data.telegram_requests.iter().position(|r| r.id == id) else {
            return;
        };
        let req_clone: TelegramRequest;
        {
            let r = &mut self.data.telegram_requests[pos];
            if r.status != "pending" {
                return;
            }
            r.status = action.to_string();
            r.resolved_at = Some(Utc::now().to_rfc3339());
            r.resolved_by_chat_id = by_chat_id;
            req_clone = r.clone();
        }
        self.persist();

        if action == "approved" {
            if req_clone.media_type == "movie" && req_clone.media_id > 0 {
                self.fetch_movie(
                    ctx,
                    req_clone.media_id,
                    Some(req_clone.title.clone()),
                    req_clone.poster_url.clone(),
                    req_clone.year,
                    false,
                );
            } else if req_clone.media_id > 0 {
                self.fetch_show(ctx, req_clone.media_id, false);
            }
            self.set_toast(format!("Approved request: {}", req_clone.title), false);
        } else {
            self.set_toast(format!("Denied request: {}", req_clone.title), false);
        }

        if req_clone.requester_chat_id != 0 && !self.data.settings.telegram_bot_token.trim().is_empty()
        {
            let s = self.data.settings.clone();
            let cid = req_clone.requester_chat_id;
            let text = format!(
                "Your request '{}' was {}.",
                req_clone.title, req_clone.status
            );
            let poster = req_clone.poster_url.clone();
            self.rt.spawn(async move {
                telegram::notify_chat_text(&s, cid, &text, poster.as_deref()).await;
            });
        }
    }

    fn refresh_live_tv(&mut self, ctx: &egui::Context) {
        if self.livetv_refreshing {
            return;
        }
        // Flush any edited source fields first (matches Electron behavior)
        self.persist();
        self.livetv_refreshing = true;
        let s = self.data.settings.clone();
        let existing = self.data.live_tv_lineup.clone();
        let tx = self.bg_tx.clone();
        let c = ctx.clone();
        self.rt.spawn(async move {
            let res = live_tv::refresh_live_tv_sources(&s, &existing)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(BgEvent::LiveTvRefreshed(res));
            c.request_repaint();
        });
    }

    fn test_live_tv_channel(&mut self, ctx: &egui::Context, channel_id: String) {
        if self.livetv_testing.contains(&channel_id) {
            return;
        }
        self.persist();
        self.livetv_testing.insert(channel_id.clone());
        let mgr = self.live_tv.clone();
        let tx = self.bg_tx.clone();
        let c = ctx.clone();
        self.rt.spawn(async move {
            let result = mgr.test_channel(&channel_id).await;
            let _ = tx.send(BgEvent::LiveTvChannelTested { channel_id, result });
            c.request_repaint();
        });
    }

    fn test_telegram(&mut self, ctx: &egui::Context) {
        if self.tg_testing {
            return;
        }
        self.tg_testing = true;
        let s = self.data.settings.clone();
        let tx = self.bg_tx.clone();
        let c = ctx.clone();
        self.rt.spawn(async move {
            let res = telegram::send_test(&s).await.map_err(|e| e.to_string());
            let _ = tx.send(BgEvent::TelegramTestDone(res));
            c.request_repaint();
        });
    }

    fn test_ftp(&mut self, ctx: &egui::Context) {
        if self.ftp_testing {
            return;
        }
        self.ftp_testing = true;
        let s = self.data.settings.clone();
        let tx = self.bg_tx.clone();
        let c = ctx.clone();
        self.rt.spawn(async move {
            let res = ftp::test_connection(&s).await.map_err(|e| e.to_string());
            let _ = tx.send(BgEvent::FtpTestDone(res));
            c.request_repaint();
        });
    }

    fn start_best_from_results(&mut self, ctx_info: TorrentSearchContext, results: &[SearchResult]) {
        match ctx_info {
            TorrentSearchContext::Movie { movie } => {
                let rules = QualityRules::for_movie(&self.data.settings, Some(&movie));
                let tkey = tried_movie_key(movie.tmdb_id);
                let tried_list = self.data.tried_torrents.get(&tkey).cloned().unwrap_or_default();
                let tried_set: HashSet<String> =
                    tried_list.iter().map(|h| h.to_ascii_lowercase()).collect();
                let untried: Vec<_> = results
                    .iter()
                    .filter(|r| !tried_set.contains(&r.info_hash))
                    .cloned()
                    .collect();
                let tried_skipped = results.len().saturating_sub(untried.len());
                let healthy = filter_quality_results(&untried, true, &rules, false);
                if let Some(best) = healthy.first() {
                    let root = self
                        .data
                        .settings
                        .movie_library_roots
                        .first()
                        .cloned()
                        .unwrap_or_else(|| self.data.settings.movie_library_root.clone());
                    if root.trim().is_empty() {
                        self.set_toast("Set a Movie folder in Settings first", true);
                        return;
                    }
                    let candidates = healthy
                        .iter()
                        .map(|r| TorrentCandidate {
                            magnet: r.magnet.clone(),
                            info_hash: Some(r.info_hash.clone()),
                            title: Some(r.title.clone()),
                        })
                        .collect();
                    self.launch_download_request(StartDownloadRequest {
                        magnet: best.magnet.clone(),
                        target: DownloadTarget::Movie {
                            movie,
                            movie_root: root,
                        },
                        quality: rules,
                        candidates,
                        tried_hashes: tried_list,
                        resume_work_dir: None,
                        torrent_bytes: None,
                        source_torrent_file: None,
                    });
                    self.set_toast(format!("Started: {}", best.title), false);
                    self.tab = Tab::Downloads;
                } else {
                    let msg = summarize_auto_rejects(&untried, true, &rules, false, tried_skipped);
                    self.set_toast(format!("No matching torrent found ({})", msg), true);
                }
            }
            TorrentSearchContext::Episode {
                show,
                season,
                episode,
                episode_title,
            } => {
                let rules = QualityRules::for_episode(&self.data.settings, Some(&show));
                let tkey = tried_episode_key(show.tmdb_id, season, episode);
                let tried_list = self.data.tried_torrents.get(&tkey).cloned().unwrap_or_default();
                let tried_set: HashSet<String> =
                    tried_list.iter().map(|h| h.to_ascii_lowercase()).collect();
                let untried: Vec<_> = results
                    .iter()
                    .filter(|r| !tried_set.contains(&r.info_hash))
                    .cloned()
                    .collect();
                let tried_skipped = results.len().saturating_sub(untried.len());
                let healthy = filter_quality_results(&untried, false, &rules, false);
                if let Some(best) = healthy.first() {
                    let root = self
                        .data
                        .settings
                        .library_roots
                        .first()
                        .cloned()
                        .unwrap_or_else(|| self.data.settings.library_root.clone());
                    if root.trim().is_empty() {
                        self.set_toast("Set a TV folder in Settings first", true);
                        return;
                    }
                    let candidates = healthy
                        .iter()
                        .map(|r| TorrentCandidate {
                            magnet: r.magnet.clone(),
                            info_hash: Some(r.info_hash.clone()),
                            title: Some(r.title.clone()),
                        })
                        .collect();
                    self.launch_download_request(StartDownloadRequest {
                        magnet: best.magnet.clone(),
                        target: DownloadTarget::Episode {
                            show,
                            season,
                            episode,
                            episode_title,
                            library_root: root,
                        },
                        quality: rules,
                        candidates,
                        tried_hashes: tried_list,
                        resume_work_dir: None,
                        torrent_bytes: None,
                        source_torrent_file: None,
                    });
                    self.set_toast(format!("Started: {}", best.title), false);
                    self.tab = Tab::Downloads;
                } else {
                    let msg = summarize_auto_rejects(&untried, false, &rules, false, tried_skipped);
                    self.set_toast(format!("No matching torrent found ({})", msg), true);
                }
            }
        }
    }

    fn open_episode_torrent_search(
        &mut self,
        ctx: &egui::Context,
        show: Show,
        season: i32,
        episode: i32,
        episode_title: String,
        auto_start_best: bool,
    ) {
        self.torrent_search_ctx = Some(TorrentSearchContext::Episode {
            show: show.clone(),
            season,
            episode,
            episode_title,
        });
        self.torrent_results.clear();
        self.torrent_searching = true;
        let settings = self.data.settings.clone();
        let pref = show
            .preferred_resolution
            .clone()
            .unwrap_or_else(|| settings.default_resolution.clone());
        let tx = self.bg_tx.clone();
        let c = ctx.clone();
        self.rt.spawn(async move {
            let results = search::search_episode_torrents(
                &settings,
                &show.name,
                season,
                episode,
                &pref,
                show.imdb_id.as_deref(),
            )
            .await;
            let _ = tx.send(BgEvent::TorrentSearchDone {
                results,
                auto_start_best,
            });
            c.request_repaint();
        });
    }

    fn open_movie_torrent_search(
        &mut self,
        ctx: &egui::Context,
        movie: Movie,
        auto_start_best: bool,
    ) {
        self.torrent_search_ctx = Some(TorrentSearchContext::Movie {
            movie: movie.clone(),
        });
        self.torrent_results.clear();
        self.torrent_searching = true;
        let settings = self.data.settings.clone();
        let pref = movie
            .preferred_resolution
            .clone()
            .unwrap_or_else(|| settings.default_movie_resolution.clone());
        let tx = self.bg_tx.clone();
        let c = ctx.clone();
        self.rt.spawn(async move {
            let results = search::search_movie_torrents(
                &settings,
                &movie.title,
                movie.release_year,
                &pref,
                movie.imdb_id.as_deref(),
            )
            .await;
            let _ = tx.send(BgEvent::TorrentSearchDone {
                results,
                auto_start_best,
            });
            c.request_repaint();
        });
    }

    fn start_auto_hunt(&mut self, ctx: &egui::Context) {
        self.start_auto_hunt_internal(ctx, false);
    }

    fn start_auto_hunt_internal(&mut self, ctx: &egui::Context, quiet: bool) {
        if self.hunting {
            return;
        }
        if quiet {
            if self.vpn.kill_switch_active() {
                return;
            }
        } else if !self.ensure_vpn_allows_torrents() {
            return;
        }
        // Instant in-memory air-date update only; full 1-pass disk check runs off the UI thread inside `plan_auto_hunt`!
        for s in &mut self.data.shows {
            refresh_show_air_dates_in_memory(s, &self.data.episode_overrides);
        }
        self.hunting = true;
        self.hunt_was_quiet = quiet;
        let data_clone = self.data.clone();
        let mut busy_eps = HashSet::new();
        let mut busy_mov = HashSet::new();
        for d in self.engine.list() {
            if d.kind.as_deref() == Some("movie") {
                if let Some(mid) = d.movie_id {
                    busy_mov.insert(mid);
                }
            } else {
                busy_eps.insert((d.show_id, d.season_number, d.episode_number));
            }
        }
        let tx = self.bg_tx.clone();
        let c = ctx.clone();
        self.rt.spawn(async move {
            let intents = hunt::plan_auto_hunt(data_clone, busy_eps, busy_mov).await;
            let _ = tx.send(BgEvent::HuntPlanned(intents));
            c.request_repaint();
        });
    }

    /// Automatic startup & periodic library refresh + auto-hunt scheduler (matches Electron).
    fn tick_scheduler(&mut self, ctx: &egui::Context) {
        // 0. Restore persisted incomplete downloads from previous session once VPN is ready (matches Electron)
        if !self.pending_restore_downloads.is_empty() && !self.vpn.kill_switch_active() {
            let to_restore = std::mem::take(&mut self.pending_restore_downloads);
            let mut resumed = 0usize;
            for d in to_restore {
                let resume_dir = if !d.save_path.trim().is_empty()
                    && std::path::Path::new(d.save_path.trim()).is_dir()
                {
                    Some(PathBuf::from(d.save_path.trim()))
                } else {
                    None
                };
                if d.kind.as_deref() == Some("movie") {
                    let mid = d.movie_id.unwrap_or(d.show_id);
                    if let Some(movie) = self.data.movies.iter().find(|m| m.tmdb_id == mid).cloned()
                    {
                        let root = self
                            .data
                            .settings
                            .movie_library_roots
                            .first()
                            .cloned()
                            .unwrap_or_else(|| self.data.settings.movie_library_root.clone());
                        if !root.trim().is_empty() {
                            let mut rules =
                                QualityRules::for_movie(&self.data.settings, Some(&movie));
                            if d.manual_override {
                                rules = rules.manual_override();
                            }
                            self.launch_download_request(StartDownloadRequest {
                                magnet: d.magnet,
                                target: DownloadTarget::Movie {
                                    movie,
                                    movie_root: root,
                                },
                                quality: rules,
                                candidates: Vec::new(),
                                tried_hashes: d.tried_info_hashes,
                                resume_work_dir: resume_dir,
                                torrent_bytes: None,
                                source_torrent_file: None,
                            });
                            resumed += 1;
                        }
                    }
                } else if let Some(show) =
                    self.data.shows.iter().find(|s| s.tmdb_id == d.show_id).cloned()
                {
                    let root = self
                        .data
                        .settings
                        .library_roots
                        .first()
                        .cloned()
                        .unwrap_or_else(|| self.data.settings.library_root.clone());
                    if !root.trim().is_empty() {
                        let mut rules = QualityRules::for_episode(&self.data.settings, Some(&show));
                        if d.manual_override {
                            rules = rules.manual_override();
                        }
                        self.launch_download_request(StartDownloadRequest {
                            magnet: d.magnet,
                            target: DownloadTarget::Episode {
                                show,
                                season: d.season_number,
                                episode: d.episode_number,
                                episode_title: d.episode_title,
                                library_root: root,
                            },
                            quality: rules,
                            candidates: Vec::new(),
                            tried_hashes: d.tried_info_hashes,
                            resume_work_dir: resume_dir,
                            torrent_bytes: None,
                            source_torrent_file: None,
                        });
                        resumed += 1;
                    }
                }
            }
            if resumed > 0 {
                append_log(
                    "download",
                    &format!("Restored {} persisted download(s) from last session", resumed),
                );
                self.set_toast(
                    format!("Resumed {} download(s) from last session", resumed),
                    false,
                );
            }
            // Sweep any leftover `nf-*` staging folders from past sessions / crashes / Electron
            // while strictly protecting every active or just-resumed download folder.
            self.trigger_staging_cleanup(ctx, true);
        }

        // 1. One-time startup auto-hunt once app has settled (~15s) and VPN (if enabled) is up.
        if !self.startup_hunt_done {
            let elapsed = self.started_at.elapsed().as_secs();
            if !self.data.settings.auto_download_enabled {
                self.startup_hunt_done = true;
            } else if elapsed >= 15 {
                if !self.vpn.kill_switch_active() {
                    self.startup_hunt_done = true;
                    append_log("hunt", "Running startup auto-hunt pass");
                    self.start_auto_hunt_internal(ctx, true);
                } else if elapsed >= 120 {
                    // Stop waiting after 2 minutes if VPN never connected; periodic timer will retry later.
                    self.startup_hunt_done = true;
                }
            }
        }

        // 2. Periodic library refresh + auto-hunt every `refresh_interval_minutes`.
        let interval_min = self.data.settings.refresh_interval_minutes;
        if interval_min > 0
            && self.last_scheduled_cycle.elapsed().as_secs() >= interval_min.saturating_mul(60)
        {
            self.last_scheduled_cycle = std::time::Instant::now();
            self.trigger_staging_cleanup(ctx, true);
            if !self.refreshing_all && !self.hunting {
                if !self.data.shows.is_empty() {
                    append_log(
                        "library",
                        &format!(
                            "Scheduled library refresh + auto-hunt (every {} min)",
                            interval_min
                        ),
                    );
                    self.start_refresh_all_internal(ctx, true);
                } else if self.data.settings.auto_download_enabled && !self.vpn.kill_switch_active()
                {
                    self.start_auto_hunt_internal(ctx, true);
                }
            }
        }

        // 3. Telegram daily briefing (20s after boot, then every 15 minutes — matches Electron)
        if self.data.settings.telegram_enabled && self.data.settings.telegram_daily_briefing {
            let due = (!self.startup_briefing_checked && self.started_at.elapsed().as_secs() >= 20)
                || self.last_briefing_check.elapsed().as_secs() >= 15 * 60;
            if due {
                self.startup_briefing_checked = true;
                self.last_briefing_check = std::time::Instant::now();
                let settings_c = self.data.settings.clone();
                let history: Vec<serde_json::Value> = self
                    .data
                    .extra
                    .get("downloadHistory")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                self.rt.spawn(async move {
                    let _ = telegram::maybe_send_daily_briefing(&settings_c, &history).await;
                });
            }
        }

        // 4. Live TV 12-hour automatic IPTV/XMLTV refresh (plus startup check 10s after boot if stale)
        if self.data.settings.live_tv_enabled
            && self.data.settings.live_tv_source_type != "none"
            && !self.livetv_refreshing
        {
            let stale_on_boot = !self.startup_livetv_checked
                && self.started_at.elapsed().as_secs() >= 10
                && live_tv::xmltv_cache_age_secs()
                    .map(|age| age > 12 * 3600)
                    .unwrap_or(true);
            let periodic_due = self.last_livetv_auto_refresh.elapsed().as_secs() >= 12 * 3600;
            if !self.startup_livetv_checked && self.started_at.elapsed().as_secs() >= 10 {
                self.startup_livetv_checked = true;
            }
            if stale_on_boot || periodic_due {
                self.last_livetv_auto_refresh = std::time::Instant::now();
                append_log("livetv", "Running scheduled 12h IPTV / XMLTV refresh");
                self.refresh_live_tv(ctx);
            }
        }

        // 5. Activity Log live auto-refresh when viewing Logs with Live enabled
        if self.tab == Tab::Logs && self.log_live && self.last_log_poll.elapsed().as_secs() >= 3 {
            self.last_log_poll = std::time::Instant::now();
            self.reload_logs_async(ctx);
        }

        // 6. Periodic background app update check (every 30 minutes) + OpenVPN check (every 12 hours)
        if !self.update_checking
            && !self.update_downloading
            && self.last_update_check.elapsed().as_secs() >= 30 * 60
        {
            self.last_update_check = std::time::Instant::now();
            self.check_updates_quiet(ctx);
        }
        if !self.ovpn_checking
            && !self.ovpn_downloading
            && self.last_ovpn_check.elapsed().as_secs() >= 12 * 3600
        {
            self.last_ovpn_check = std::time::Instant::now();
            let installed_ver = self.vpn.status().openvpn_version.clone();
            let tx = self.bg_tx.clone();
            let c = ctx.clone();
            self.rt.spawn(async move {
                let res = vpn::check_openvpn_update(installed_ver)
                    .await
                    .map_err(|e| e.to_string());
                let _ = tx.send(BgEvent::OpenVpnUpdateChecked(res));
                c.request_repaint();
            });
        }
    }

    fn trigger_staging_cleanup(&self, ctx: &egui::Context, quiet: bool) {
        let process_folder = self.data.settings.process_folder.clone();
        let mut protected = self.engine.active_work_dirs();
        for d in &self.data.downloads {
            let sp = d.save_path.trim();
            if !sp.is_empty() {
                protected.push(PathBuf::from(sp));
            }
        }
        let tx = self.bg_tx.clone();
        let c = ctx.clone();
        self.rt.spawn_blocking(move || {
            let (removed, bytes_freed) =
                crate::torrent_engine::cleanup_orphaned_work_dirs(&process_folder, &protected);
            let _ = tx.send(BgEvent::StagingCleaned {
                removed,
                bytes_freed,
                quiet,
            });
            c.request_repaint();
        });
    }

    fn open_folder_scan_modal(&mut self, scope: ScanScope) {
        self.scan_modal_open = true;
        self.scan_scope = scope;
        self.scan_preview = None;
        self.scan_import_result = None;
        self.scan_progress_msg.clear();
    }

    fn start_folder_scan(&mut self, ctx: &egui::Context) {
        if self.scan_running || self.scan_importing {
            return;
        }
        self.scan_running = true;
        self.scan_preview = None;
        self.scan_import_result = None;
        self.scan_progress_msg = "Scanning configured library folders…".into();
        let scope = self.scan_scope;
        let settings = self.data.settings.clone();
        let shows = self.data.shows.clone();
        let movies = self.data.movies.clone();
        let tx = self.bg_tx.clone();
        let c = ctx.clone();
        self.rt.spawn(async move {
            let tx_p = tx.clone();
            let c_p = c.clone();
            let preview = library_scan::scan_library_folders(
                scope,
                settings,
                shows,
                movies,
                move |msg| {
                    let _ = tx_p.send(BgEvent::FolderScanProgress(msg));
                    c_p.request_repaint();
                },
            )
            .await;
            let _ = tx.send(BgEvent::FolderScanPreviewReady(preview));
            c.request_repaint();
        });
    }

    fn start_folder_scan_import(&mut self, ctx: &egui::Context) {
        if self.scan_importing || self.scan_running {
            return;
        }
        let Some(ref preview) = self.scan_preview else {
            return;
        };
        let items = preview.candidates.clone();
        self.scan_importing = true;
        self.scan_progress_msg = "Importing selected items…".into();
        let settings = self.data.settings.clone();
        let overrides = self.data.episode_overrides.clone();
        let tx = self.bg_tx.clone();
        let c = ctx.clone();
        self.rt.spawn(async move {
            let tx_p = tx.clone();
            let c_p = c.clone();
            let outcome = library_scan::import_scan_candidates(
                items,
                settings,
                overrides,
                move |msg| {
                    let _ = tx_p.send(BgEvent::FolderScanProgress(msg));
                    c_p.request_repaint();
                },
            )
            .await;
            let _ = tx.send(BgEvent::FolderScanImportDone(outcome));
            c.request_repaint();
        });
    }

    fn start_manual_torrent_resolve(
        &mut self,
        ctx: &egui::Context,
        parsed: Result<ParsedManualTorrent, String>,
    ) {
        if self.manual_torrent_busy {
            return;
        }
        let mut parsed = match parsed {
            Ok(p) => p,
            Err(e) => {
                self.manual_torrent_error = Some(e);
                return;
            }
        };
        if !self.ensure_vpn_allows_torrents() {
            return;
        }
        self.manual_torrent_busy = true;
        self.manual_torrent_error = None;
        let kind = self.manual_media_kind;
        let title_override = self.manual_title_override.trim().to_string();
        let season_override = self
            .manual_season_override
            .trim()
            .parse::<i32>()
            .ok()
            .filter(|&n| n >= 0);
        let episode_override = self
            .manual_episode_override
            .trim()
            .parse::<i32>()
            .ok()
            .filter(|&n| n >= 0);
        let year_override = self
            .manual_year_override
            .trim()
            .parse::<i32>()
            .ok()
            .filter(|&y| (1880..=2100).contains(&y));
        let shows = self.data.shows.clone();
        let movies = self.data.movies.clone();
        let settings = self.data.settings.clone();
        let vpn_st = self.vpn.status();
        let bind_dev = vpn_st.bind_address.or(vpn_st.bind_device_name);
        let engine = self.engine.clone();
        let tx = self.bg_tx.clone();
        let c = ctx.clone();
        self.rt.spawn(async move {
            // Bare magnet (no `&dn=`) or season-only name without explicit overrides:
            // fetch lightweight metadata (`list_only`) over the VPN session to learn the
            // real torrent name & video filenames before matching TVMaze/IMDb.
            let needs_metadata = parsed.torrent_bytes.is_none()
                && title_override.is_empty()
                && (!parsed.has_display_name
                    || (kind == ManualMediaKind::Auto
                        && parsed.season.is_some()
                        && parsed.episode.is_none()));
            if needs_metadata {
                append_log(
                    "download",
                    "Manual magnet has no display name — fetching torrent metadata to detect TV show vs Movie…",
                );
                match engine
                    .fetch_magnet_metadata_preview(parsed.magnet.clone(), settings, bind_dev)
                    .await
                {
                    Ok((meta_name, file_names, bytes)) => {
                        parsed.apply_metadata_name(&meta_name, &file_names);
                        if !bytes.is_empty() {
                            parsed.torrent_bytes = Some(bytes);
                        }
                        append_log(
                            "download",
                            &format!(
                                "Manual magnet metadata resolved: name=\"{}\" -> title=\"{}\" S={:?} E={:?} year={:?}",
                                meta_name,
                                parsed.parsed_title,
                                parsed.season,
                                parsed.episode,
                                parsed.year
                            ),
                        );
                    }
                    Err(e) => {
                        if !parsed.has_display_name {
                            let _ = tx.send(BgEvent::ManualTorrentResolved(Err(e.to_string())));
                            c.request_repaint();
                            return;
                        }
                    }
                }
            }

            if !title_override.is_empty() {
                parsed.parsed_title = title_override;
            }
            if let Some(s) = season_override {
                parsed.season = Some(s);
            }
            if let Some(e) = episode_override {
                parsed.episode = Some(e);
            }
            if let Some(y) = year_override {
                parsed.year = Some(y);
            }

            let q = parsed.parsed_title.trim().to_string();
            if q.is_empty() {
                let _ = tx.send(BgEvent::ManualTorrentResolved(Err(
                    "Could not detect a title — select TV Show or Movie and enter the title."
                        .into(),
                )));
                c.request_repaint();
                return;
            }

            let norm = |s: &str| {
                s.chars()
                    .filter(|c| c.is_alphanumeric() || c.is_whitespace())
                    .collect::<String>()
                    .to_ascii_lowercase()
            };
            let q_norm = norm(&q);

            let find_tv = async |q_str: &str, q_n: &str| -> Result<Option<Show>, String> {
                if let Some(s) = shows
                    .iter()
                    .find(|s| !q_n.is_empty() && norm(&s.name) == q_n)
                    .cloned()
                {
                    return Ok(Some(s));
                }
                match tvmaze::search_shows(q_str).await {
                    Ok(hits) if !hits.is_empty() => tvmaze::fetch_show_with_episodes(hits[0].id)
                        .await
                        .map(Some)
                        .map_err(|e| format!("Could not fetch TVMaze show: {}", e)),
                    _ => Ok(None),
                }
            };

            let find_movie = async |q_str: &str,
                                    q_n: &str,
                                    yr: Option<i32>|
                   -> Result<Option<Movie>, String> {
                if let Some(m) = movies
                    .iter()
                    .find(|m| !q_n.is_empty() && norm(&m.title) == q_n)
                    .cloned()
                {
                    return Ok(Some(m));
                }
                let mq = match yr {
                    Some(y) => format!("{} {}", q_str, y),
                    None => q_str.to_string(),
                };
                match imdb::search_movies(&mq).await {
                    Ok(hits) if !hits.is_empty() => {
                        let h = &hits[0];
                        imdb::fetch_movie_detail(
                            h.id,
                            Some(&h.title),
                            h.poster_url.clone(),
                            h.release_year,
                        )
                        .await
                        .map(Some)
                        .map_err(|e| format!("Could not fetch IMDb movie: {}", e))
                    }
                    _ => Ok(None),
                }
            };

            let res: Result<(ParsedManualTorrent, Option<Show>, Option<Movie>), String> =
                match kind {
                    ManualMediaKind::TvShow => find_tv(&q, &q_norm)
                        .await
                        .map(|opt_s| (parsed, opt_s, None)),
                    ManualMediaKind::Movie => find_movie(&q, &q_norm, parsed.year)
                        .await
                        .map(|opt_m| (parsed, None, opt_m)),
                    ManualMediaKind::Auto => {
                        if parsed.season.is_some() {
                            find_tv(&q, &q_norm)
                                .await
                                .map(|opt_s| (parsed, opt_s, None))
                        } else {
                            match find_movie(&q, &q_norm, parsed.year).await {
                                Ok(Some(m)) => Ok((parsed, None, Some(m))),
                                Ok(None) => find_tv(&q, &q_norm)
                                    .await
                                    .map(|opt_s| (parsed, opt_s, None)),
                                Err(e) => Err(e),
                            }
                        }
                    }
                };
            let _ = tx.send(BgEvent::ManualTorrentResolved(res));
            c.request_repaint();
        });
    }

    fn open_trailer_for_imdb(&mut self, ctx: &egui::Context, imdb_id: Option<String>, fallback_query: String) {
        let tx = self.bg_tx.clone();
        let c = ctx.clone();
        self.rt.spawn(async move {
            let res = if let Some(id) = imdb_id.filter(|s| !s.trim().is_empty()) {
                imdb::fetch_trailer_url(&id).await.map_err(|e| e.to_string())
            } else {
                Ok(format!(
                    "https://www.imdb.com/find/?q={}",
                    urlencoding::encode(&fallback_query)
                ))
            };
            let _ = tx.send(BgEvent::TrailerFetched(res));
            c.request_repaint();
        });
    }

    fn start_ffmpeg_download(&mut self, ctx: &egui::Context) {
        if self.ffmpeg_downloading {
            return;
        }
        self.ffmpeg_downloading = true;
        self.ffmpeg_progress = Some(0);
        let tx = self.bg_tx.clone();
        let c = ctx.clone();
        self.rt.spawn(async move {
            let tx_p = tx.clone();
            let c_p = c.clone();
            let res = live_tv::download_and_install_ffmpeg(move |pct| {
                let _ = tx_p.send(BgEvent::FfmpegDownloadProgress(pct));
                c_p.request_repaint();
            })
            .await
            .map_err(|e| e.to_string());
            let _ = tx.send(BgEvent::FfmpegInstalled(res));
            c.request_repaint();
        });
    }

    fn refresh_plex_status(&mut self, ctx: &egui::Context) {
        if self.plex_loading {
            return;
        }
        self.plex_loading = true;
        self.plex_loaded_once = true;
        let token = self.plex_token_input.clone();
        let tx = self.bg_tx.clone();
        let c = ctx.clone();
        self.rt.spawn(async move {
            let st = plex_control::query_plex_status(token).await;
            let _ = tx.send(BgEvent::PlexStatusLoaded(st));
            c.request_repaint();
        });
    }

    fn run_plex_action(&mut self, ctx: &egui::Context, action: &'static str) {
        let exe = self.plex_status.exe_path.clone();
        let tx = self.bg_tx.clone();
        let c = ctx.clone();
        self.rt.spawn_blocking(move || {
            let res = match action {
                "start" => plex_control::start_plex(exe.as_deref())
                    .map(|_| "Started Plex Media Server".into()),
                "stop" => plex_control::stop_plex(false)
                    .map(|_| "Stopped Plex Media Server".into()),
                "kill" => plex_control::stop_plex(true)
                    .map(|_| "Killed Plex Media Server".into()),
                "restart" => plex_control::restart_plex(exe.as_deref())
                    .map(|_| "Restarted Plex Media Server".into()),
                _ => Err(anyhow::anyhow!("Unknown Plex action")),
            }
            .map_err(|e| e.to_string());
            let _ = tx.send(BgEvent::PlexActionDone(res));
            c.request_repaint();
        });
    }

    fn start_tv_search(&mut self, ctx: &egui::Context) {
        let q = self.tv_search_input.trim().to_string();
        if q.is_empty() {
            return;
        }
        self.tv_searching = true;
        let tx = self.bg_tx.clone();
        let c = ctx.clone();
        self.rt.spawn(async move {
            let res = tvmaze::search_shows(&q).await.map_err(|e| e.to_string());
            let _ = tx.send(BgEvent::TvSearchDone(res));
            c.request_repaint();
        });
    }

    fn start_auto_hunt_for_show(&mut self, ctx: &egui::Context, show_id: i64) {
        if !self.ensure_vpn_allows_torrents() {
            return;
        }
        let Some(show) = self.data.shows.iter().find(|s| s.tmdb_id == show_id).cloned() else {
            return;
        };
        let mut single = self.data.clone();
        single.shows = vec![show];
        single.movies.clear();
        let mut busy_eps = HashSet::new();
        for d in self.engine.list() {
            if d.kind.as_deref() != Some("movie") {
                busy_eps.insert((d.show_id, d.season_number, d.episode_number));
            }
        }
        self.hunting = true;
        self.hunt_was_quiet = false;
        let tx = self.bg_tx.clone();
        let c = ctx.clone();
        self.rt.spawn(async move {
            let intents = hunt::plan_auto_hunt(single, busy_eps, HashSet::new()).await;
            let _ = tx.send(BgEvent::HuntPlanned(intents));
            c.request_repaint();
        });
    }

    fn fetch_show(&mut self, ctx: &egui::Context, maze_id: i64, select_after: bool) {
        self.fetch_show_with_policy(ctx, maze_id, select_after, AddShowPolicy::Manual);
    }

    fn fetch_show_with_policy(
        &mut self,
        ctx: &egui::Context,
        maze_id: i64,
        select_after: bool,
        policy: AddShowPolicy,
    ) {
        let tx = self.bg_tx.clone();
        let c = ctx.clone();
        self.rt.spawn(async move {
            let res = tvmaze::fetch_show_with_episodes(maze_id)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(BgEvent::ShowFetched {
                show: res,
                select_after,
                policy,
            });
            c.request_repaint();
        });
    }

    fn start_local_disk_scan(&mut self, ctx: &egui::Context, notify: bool) {
        if self.scanning_disks {
            return;
        }
        self.scanning_disks = true;
        let mut shows_bg = self.data.shows.clone();
        let mut movies_bg = self.data.movies.clone();
        let settings_bg = self.data.settings.clone();
        let overrides_bg = self.data.episode_overrides.clone();
        let tx = self.bg_tx.clone();
        let c = ctx.clone();
        self.rt.spawn_blocking(move || {
            let summary = scan_all_local_statuses(
                &mut shows_bg,
                &mut movies_bg,
                &settings_bg,
                &overrides_bg,
            );
            append_log(
                "library",
                &format!(
                    "Local disk scan complete: {}/{} episode(s) on disk across {} TV root(s), {}/{} movie(s) across {} movie root(s)",
                    summary.episodes_downloaded,
                    summary.episodes_total,
                    summary.tv_roots_mounted,
                    summary.movies_downloaded,
                    summary.movies_total,
                    summary.movie_roots_mounted,
                ),
            );
            let _ = tx.send(BgEvent::LocalStatusesRefreshed {
                shows: shows_bg,
                movies: movies_bg,
                summary,
                notify,
            });
            c.request_repaint();
        });
    }

    fn start_refresh_all(&mut self, ctx: &egui::Context) {
        self.start_refresh_all_internal(ctx, false);
    }

    fn start_refresh_all_internal(&mut self, ctx: &egui::Context, quiet: bool) {
        if self.refreshing_all || self.data.shows.is_empty() {
            return;
        }
        self.refreshing_all = true;
        self.refresh_was_quiet = quiet;
        let existing_shows: Vec<Show> = self.data.shows.clone();
        let total = existing_shows.len();
        self.refresh_progress = (0, total);
        let settings_bg = self.data.settings.clone();
        let overrides_bg = self.data.episode_overrides.clone();
        let tx = self.bg_tx.clone();
        let c = ctx.clone();
        self.rt.spawn(async move {
            // Build top-level TV root index ONCE off the UI thread so every refreshed show scans all libraries quickly
            let tv_index = std::sync::Arc::new(
                tokio::task::spawn_blocking(move || TvRootIndex::scan(&settings_bg))
                    .await
                    .unwrap_or_else(|_| TvRootIndex::scan(&Default::default())),
            );
            let overrides_arc = std::sync::Arc::new(overrides_bg);
            for (idx, existing) in existing_shows.into_iter().enumerate() {
                let id = existing.tmdb_id;
                let fetched = tvmaze::fetch_show_with_episodes(id).await.ok();
                let updated = if let Some(mut s) = fetched {
                    preserve_show_state_on_refresh(&existing, &mut s);
                    let idx_ref = tv_index.clone();
                    let ov_ref = overrides_arc.clone();
                    tokio::task::spawn_blocking(move || {
                        store::refresh_show_local_statuses_with_index(&mut s, &ov_ref, &idx_ref);
                        let _ = nfo::ensure_tvshow_nfo_with_index(&s, &idx_ref);
                        s
                    })
                    .await
                    .ok()
                } else {
                    None
                };
                let _ = tx.send(BgEvent::RefreshAllProgress {
                    done: idx + 1,
                    total,
                    updated,
                });
                c.request_repaint();
                tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            }
            let _ = tx.send(BgEvent::RefreshAllDone);
            c.request_repaint();
        });
    }

    fn start_movie_search(&mut self, ctx: &egui::Context) {
        let q = self.movie_search_input.trim().to_string();
        if q.is_empty() {
            return;
        }
        self.movie_searching = true;
        let tx = self.bg_tx.clone();
        let c = ctx.clone();
        self.rt.spawn(async move {
            let res = imdb::search_movies(&q).await.map_err(|e| e.to_string());
            let _ = tx.send(BgEvent::MovieSearchDone(res));
            c.request_repaint();
        });
    }

    fn fetch_movie(
        &mut self,
        ctx: &egui::Context,
        id: i64,
        title: Option<String>,
        poster: Option<String>,
        year: Option<i32>,
        select_after: bool,
    ) {
        let tx = self.bg_tx.clone();
        let c = ctx.clone();
        self.rt.spawn(async move {
            let res = imdb::fetch_movie_detail(id, title.as_deref(), poster, year)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(BgEvent::MovieFetched {
                movie: res,
                select_after,
            });
            c.request_repaint();
        });
    }

    fn check_updates(&mut self, ctx: &egui::Context) {
        if self.update_checking {
            return;
        }
        self.persist();
        self.last_update_check = std::time::Instant::now();
        self.update_checking = true;
        self.update_error = None;
        self.update_message = Some("Checking GitHub Releases…".into());
        let channel = self.data.settings.update_channel.clone();
        let tx = self.bg_tx.clone();
        let c = ctx.clone();
        self.rt.spawn(async move {
            let res = updater::check_for_updates(&channel)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(BgEvent::UpdateChecked { res, quiet: false });
            c.request_repaint();
        });
    }

    fn check_updates_quiet(&mut self, ctx: &egui::Context) {
        if self.update_checking || self.update_downloading {
            return;
        }
        self.update_checking = true;
        let channel = self.data.settings.update_channel.clone();
        let tx = self.bg_tx.clone();
        let c = ctx.clone();
        self.rt.spawn(async move {
            let res = updater::check_for_updates(&channel)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(BgEvent::UpdateChecked { res, quiet: true });
            c.request_repaint();
        });
    }

    fn download_update(&mut self, ctx: &egui::Context) {
        let Some(info) = self.update_available.clone() else {
            return;
        };
        if self.update_downloading {
            return;
        }
        self.update_downloading = true;
        self.update_progress = Some(0);
        self.update_error = None;
        let tx = self.bg_tx.clone();
        let c = ctx.clone();
        self.rt.spawn(async move {
            let tx_prog = tx.clone();
            let c_prog = c.clone();
            let res = updater::download_and_verify_installer(&info, move |pct| {
                let _ = tx_prog.send(BgEvent::UpdateDownloadProgress(pct));
                c_prog.request_repaint();
            })
            .await
            .map_err(|e| e.to_string());
            let _ = tx.send(BgEvent::UpdateDownloaded(res));
            c.request_repaint();
        });
    }

    fn check_openvpn_updates(&mut self, ctx: &egui::Context) {
        if self.ovpn_checking || self.ovpn_downloading {
            return;
        }
        self.ovpn_checking = true;
        self.ovpn_error = None;
        self.ovpn_message = Some("Checking openvpn.net for latest Windows release…".into());
        let vpn = self.vpn.clone();
        let tx = self.bg_tx.clone();
        let c = ctx.clone();
        self.rt.spawn(async move {
            let installed_ver = tokio::task::spawn_blocking(move || {
                vpn.refresh_openvpn_installation();
                vpn.status().openvpn_version
            })
            .await
            .ok()
            .flatten();
            let res = vpn::check_openvpn_update(installed_ver)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(BgEvent::OpenVpnUpdateChecked(res));
            c.request_repaint();
        });
    }

    fn download_openvpn_update(&mut self, ctx: &egui::Context) {
        let Some(info) = self.ovpn_available.clone() else {
            return;
        };
        if self.ovpn_downloading {
            return;
        }
        self.ovpn_downloading = true;
        self.ovpn_progress = Some(0);
        self.ovpn_error = None;
        let tx = self.bg_tx.clone();
        let c = ctx.clone();
        self.rt.spawn(async move {
            let tx_prog = tx.clone();
            let c_prog = c.clone();
            let res = vpn::download_openvpn_msi(&info, move |pct| {
                let _ = tx_prog.send(BgEvent::OpenVpnDownloadProgress(pct));
                c_prog.request_repaint();
            })
            .await
            .map_err(|e| e.to_string());
            let _ = tx.send(BgEvent::OpenVpnDownloaded(res));
            c.request_repaint();
        });
    }

    fn draw_poster_rounded(
        &mut self,
        ui: &mut Ui,
        url: Option<&str>,
        size: Vec2,
        wide: bool,
        rounding: Rounding,
    ) -> egui::Response {
        let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
        let painter = ui.painter();
        painter.rect_filled(rect, rounding, Color32::from_rgb(13, 14, 18));
        if let Some(u) = url.filter(|s| !s.trim().is_empty()) {
            if let Some(tex) = self.posters.get_or_request(ui.ctx(), u, wide) {
                paint_rounded_image(
                    painter,
                    rect,
                    rounding,
                    tex.id(),
                    tex.size_vec2(),
                    Color32::WHITE,
                );
                return resp;
            }
        }
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            if url.is_some() { "…" } else { "No art" },
            egui::FontId::proportional(12.0),
            TEXT_MUTED,
        );
        resp
    }

    fn draw_poster(&mut self, ui: &mut Ui, url: Option<&str>, size: Vec2, wide: bool) {
        let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        let painter = ui.painter();
        let rounding = Rounding::same(6.0);
        painter.rect_filled(rect, rounding, Color32::from_rgb(13, 14, 18));
        if let Some(u) = url.filter(|s| !s.trim().is_empty()) {
            if let Some(tex) = self.posters.get_or_request(ui.ctx(), u, wide) {
                paint_rounded_image(
                    painter,
                    rect,
                    rounding,
                    tex.id(),
                    tex.size_vec2(),
                    Color32::WHITE,
                );
                painter.rect_stroke(rect, rounding, Stroke::new(1.0_f32, BORDER));
                return;
            }
        }
        painter.rect_stroke(rect, rounding, Stroke::new(1.0_f32, BORDER));
        let placeholder = if size.x <= 36.0 {
            if url.is_some() { "…" } else { "TV" }
        } else if url.is_some() {
            "…"
        } else {
            "No art"
        };
        let font_sz = if size.x <= 36.0 { 9.5 } else { 12.0 };
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            placeholder,
            egui::FontId::new(font_sz, font_semibold()),
            TEXT_MUTED,
        );
    }

    fn render_sidebar(&mut self, ctx: &egui::Context) {
        let vpn_st = self.vpn.status();
        egui::SidePanel::left("nightfeed_nav")
            .exact_width(220.0)
            .resizable(false)
            .frame(
                Frame::none()
                    .fill(BG_SIDEBAR)
                    .inner_margin(egui::Margin::symmetric(14.0, 20.0)),
            )
            .show(ctx, |ui| {
                // Crisp right-edge hairline separator only (never a 4-sided box)
                let panel_rect = ui.max_rect().expand2(Vec2::new(14.0, 20.0));
                ui.painter().line_segment(
                    [
                        egui::pos2(panel_rect.right() - 0.5, panel_rect.top()),
                        egui::pos2(panel_rect.right() - 0.5, panel_rect.bottom()),
                    ],
                    Stroke::new(1.0_f32, BORDER_SUBTLE),
                );

                // Brand header
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    ui.add_space(6.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.label(
                            RichText::new("Nightfeed")
                                .family(font_bold())
                                .size(22.0)
                                .color(GOLD),
                        );
                        ui.label(
                            RichText::new("TV & MOVIES · RUST BETA")
                                .family(font_semibold())
                                .size(9.5)
                                .color(TEXT_MUTED),
                        );
                    });
                });
                ui.add_space(16.0);

                let active_dl = self.live_downloads.len();
                let pending_req = self
                    .data
                    .telegram_requests
                    .iter()
                    .filter(|r| r.status == "pending")
                    .count();
                let groups: [(&str, &[(Tab, NavIcon, &str, Option<usize>)]); 3] = [
                    (
                        "MEDIA",
                        &[
                            (Tab::Library, NavIcon::Library, "Library", Some(self.data.shows.len())),
                            (Tab::Calendar, NavIcon::Calendar, "Calendar", None),
                            (Tab::Movies, NavIcon::Movies, "Movies", Some(self.data.movies.len())),
                            (
                                Tab::Downloads,
                                NavIcon::Downloads,
                                "Downloads",
                                (active_dl > 0).then_some(active_dl),
                            ),
                        ],
                    ),
                    (
                        "SERVICES",
                        &[
                            (
                                Tab::Requests,
                                NavIcon::Requests,
                                "Requests",
                                (pending_req > 0).then_some(pending_req),
                            ),
                            (Tab::LiveTv, NavIcon::LiveTv, "Live TV", None),
                            (Tab::LibraryCount, NavIcon::Library, "Library count", None),
                            (Tab::Plex, NavIcon::LiveTv, "Plex", None),
                            (Tab::Addons, NavIcon::Addons, "Addons", None),
                        ],
                    ),
                    (
                        "SYSTEM",
                        &[
                            (Tab::Settings, NavIcon::Settings, "Settings", None),
                            (Tab::Logs, NavIcon::Logs, "Logs", None),
                        ],
                    ),
                ];

                for (g_idx, (group_name, items)) in groups.iter().enumerate() {
                    if g_idx > 0 {
                        ui.add_space(10.0);
                    }
                    ui.horizontal(|ui| {
                        ui.add_space(10.0);
                        ui.label(
                            RichText::new(*group_name)
                                .family(font_semibold())
                                .size(9.5)
                                .color(Color32::from_rgb(82, 81, 78)),
                        );
                    });
                    ui.add_space(4.0);

                    for &(tab, icon, label, badge_num) in *items {
                        let active = self.tab == tab;
                        let (rect, resp) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), 34.0),
                            egui::Sense::click(),
                        );
                        let hovered = resp.hovered();
                        if active {
                            ui.painter().rect_filled(rect, Rounding::same(8.0), GOLD_SOFT);
                            ui.painter().rect_stroke(
                                rect,
                                Rounding::same(8.0),
                                Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(224, 168, 28, 52)),
                            );
                            let bar = egui::Rect::from_min_size(
                                egui::pos2(rect.left() + 1.0, rect.top() + 8.0),
                                Vec2::new(3.0, rect.height() - 16.0),
                            );
                            ui.painter().rect_filled(bar, Rounding::same(2.0), GOLD);
                        } else if hovered {
                            ui.painter().rect_filled(rect, Rounding::same(8.0), BG_HOVER);
                        }
                        let text_col = if active {
                            GOLD
                        } else if hovered {
                            TEXT_PRIMARY
                        } else {
                            TEXT_SECONDARY
                        };
                        let icon_col = if active {
                            GOLD
                        } else if hovered {
                            TEXT_PRIMARY
                        } else {
                            TEXT_MUTED
                        };
                        draw_nav_icon(
                            ui.painter(),
                            egui::pos2(rect.left() + 20.0, rect.center().y),
                            icon,
                            icon_col,
                        );
                        ui.painter().text(
                            egui::pos2(rect.left() + 36.0, rect.center().y),
                            egui::Align2::LEFT_CENTER,
                            label,
                            egui::FontId::new(
                                13.5,
                                if active {
                                    font_semibold()
                                } else {
                                    egui::FontFamily::Proportional
                                },
                            ),
                            text_col,
                        );
                        if let Some(n) = badge_num {
                            ui.painter().text(
                                egui::pos2(rect.right() - 10.0, rect.center().y),
                                egui::Align2::RIGHT_CENTER,
                                n.to_string(),
                                egui::FontId::new(11.0, font_semibold()),
                                if active { GOLD } else { TEXT_MUTED },
                            );
                        }
                        if hovered {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        if resp.clicked() {
                            self.tab = tab;
                            if tab == Tab::Logs {
                                self.reload_logs_async(ui.ctx());
                            } else if tab == Tab::Addons {
                                self.installed_addons = addons::list_installed_addons();
                                self.addon_settings_cache = addons::read_addon_settings();
                            } else if tab == Tab::Plex && !self.plex_loaded_once {
                                self.refresh_plex_status(ui.ctx());
                            }
                        }
                        ui.add_space(2.0);
                    }
                }

                ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
                    ui.label(text_muted(format!("v{} · local library", APP_VERSION), 11.0));
                    ui.add_space(6.0);
                    let (vpn_lbl, vpn_col, vpn_bg, vpn_bdr) = match vpn_st.state {
                        VpnConnectionState::Connected => (
                            format!(
                                "● VPN {}",
                                vpn_st.bind_address.as_deref().unwrap_or("Connected")
                            ),
                            OK_GREEN,
                            Color32::from_rgb(20, 38, 26),
                            Color32::from_rgb(40, 82, 54),
                        ),
                        VpnConnectionState::Connecting => (
                            "● VPN Connecting…".into(),
                            GOLD,
                            GOLD_SOFT,
                            GOLD_DIM,
                        ),
                        VpnConnectionState::Error => (
                            "● VPN Error".into(),
                            WARN_RED,
                            Color32::from_rgb(42, 21, 23),
                            Color32::from_rgb(92, 43, 47),
                        ),
                        VpnConnectionState::Disconnected => {
                            if vpn_st.kill_switch {
                                (
                                    "● Kill switch ON".into(),
                                    WARN_RED,
                                    Color32::from_rgb(42, 21, 23),
                                    Color32::from_rgb(92, 43, 47),
                                )
                            } else {
                                ("○ VPN Off".into(), TEXT_SECONDARY, BG_CARD, BORDER)
                            }
                        }
                    };
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(vpn_lbl)
                                    .family(font_semibold())
                                    .size(11.5)
                                    .color(vpn_col),
                            )
                            .fill(vpn_bg)
                            .stroke(Stroke::new(1.0_f32, vpn_bdr))
                            .rounding(Rounding::same(7.0))
                            .min_size(Vec2::new(ui.available_width(), 30.0)),
                        )
                        .clicked()
                    {
                        self.tab = Tab::Settings;
                        self.settings_section = SettingsSection::Vpn;
                    }
                });
            });
    }

    fn render_add_show_modal(&mut self, ctx: &egui::Context) {
        let Some(pending) = self.pending_add_show.clone() else {
            return;
        };

        let mut close_modal = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let mut chosen_policy: Option<AddShowPolicy> = None;

        // Dimmed backdrop scrim
        let screen = ctx.screen_rect();
        egui::Area::new(egui::Id::new("add_show_modal_backdrop"))
            .fixed_pos(screen.min)
            .order(egui::Order::Middle)
            .show(ctx, |ui| {
                let (_, resp) = ui.allocate_exact_size(screen.size(), egui::Sense::click());
                ui.painter()
                    .rect_filled(screen, Rounding::ZERO, Color32::from_black_alpha(175));
                if resp.clicked() {
                    close_modal = true;
                }
            });

        let modal_w = (screen.width() - 64.0).clamp(380.0, 470.0);
        egui::Window::new(format!("Add {}", pending.name))
            .id(egui::Id::new("add_show_policy_modal"))
            .title_bar(false)
            .resizable(false)
            .collapsible(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .min_width(modal_w)
            .max_width(modal_w)
            .order(egui::Order::Foreground)
            .frame(
                Frame::none()
                    .fill(BG_CARD)
                    .rounding(Rounding::same(12.0))
                    .stroke(Stroke::new(1.0_f32, BORDER_STRONG))
                    .shadow(Shadow {
                        offset: Vec2::new(0.0, 18.0),
                        blur: 40.0,
                        spread: 0.0,
                        color: Color32::from_black_alpha(190),
                    })
                    .inner_margin(0.0),
            )
            .show(ctx, |ui| {
                ui.set_width(modal_w);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    // Header
                    Frame::none()
                        .fill(BG_TABLE_HEAD)
                        .rounding(Rounding {
                            nw: 12.0,
                            ne: 12.0,
                            sw: 0.0,
                            se: 0.0,
                        })
                        .inner_margin(egui::Margin::symmetric(20.0, 14.0))
                        .show(ui, |ui| {
                            ui.set_width(modal_w - 40.0);
                            ui.horizontal(|ui| {
                                ui.label(text_bold(format!("Add {}", pending.name), 16.0));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ghost_btn(ui, "Close").clicked() {
                                        close_modal = true;
                                    }
                                });
                            });
                        });
                    divider(ui);

                    // Body
                    Frame::none()
                        .inner_margin(egui::Margin::symmetric(20.0, 18.0))
                        .show(ui, |ui| {
                            let inner_w = modal_w - 40.0;
                            ui.set_width(inner_w);
                            ui.label(text_dim(
                                "What should we do with episodes that already aired?",
                                13.0,
                            ));
                            ui.add_space(14.0);

                            let choices: [(AddShowPolicy, &str, &str); 3] = [
                                (
                                    AddShowPolicy::All,
                                    "Download all missing",
                                    "Past aired episodes stay wanted / missing and queue for auto-download.",
                                ),
                                (
                                    AddShowPolicy::Future,
                                    "Only future episodes",
                                    "Mark already-aired episodes as Ignored so auto-download skips them.",
                                ),
                                (
                                    AddShowPolicy::Manual,
                                    "I'll choose manually",
                                    "Add the show with computed statuses — tweak Ignored / Missing per episode later.",
                                ),
                            ];

                            for (idx, (policy, heading, desc)) in choices.iter().enumerate() {
                                if idx > 0 {
                                    ui.add_space(10.0);
                                }
                                let card_id = ui.make_persistent_id(("add_show_choice", idx));
                                let (rect, resp) = ui.allocate_exact_size(
                                    Vec2::new(inner_w, 66.0),
                                    egui::Sense::click(),
                                );
                                let hovered = resp.hovered();
                                if hovered {
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                }
                                let fill = if hovered { BG_HOVER } else { BG_INPUT };
                                let stroke_col = if hovered { GOLD_DIM } else { BORDER };
                                ui.painter().rect(
                                    rect,
                                    Rounding::same(8.0),
                                    fill,
                                    Stroke::new(1.0_f32, stroke_col),
                                );
                                let content_rect = rect.shrink2(Vec2::new(14.0, 10.0));
                                let mut child_ui = ui.new_child(
                                    egui::UiBuilder::new()
                                        .id_salt(card_id)
                                        .max_rect(content_rect)
                                        .layout(Layout::top_down(Align::Min)),
                                );
                                child_ui.spacing_mut().item_spacing.y = 4.0;
                                child_ui.add(
                                    egui::Label::new(
                                        RichText::new(*heading)
                                            .family(font_bold())
                                            .size(13.5)
                                            .color(GOLD),
                                    )
                                    .selectable(false),
                                );
                                child_ui.add(
                                    egui::Label::new(
                                        RichText::new(*desc)
                                            .size(12.0)
                                            .color(TEXT_SECONDARY),
                                    )
                                    .wrap()
                                    .selectable(false),
                                );
                                if resp.clicked() {
                                    chosen_policy = Some(*policy);
                                }
                            }
                        });
                });
            });

        if let Some(policy) = chosen_policy {
            self.pending_add_show = None;
            self.tv_search_results.clear();
            self.fetch_show_with_policy(ctx, pending.id, true, policy);
        } else if close_modal {
            self.pending_add_show = None;
        }
    }

    fn render_bottom_right_notifications(&mut self, ctx: &egui::Context) {
        // Auto-expire toasts (5s info/success, 7s errors)
        let now = std::time::Instant::now();
        self.toasts.retain(|t| {
            let ttl = if t.is_err { 7 } else { 5 };
            now.duration_since(t.created_at).as_secs() < ttl
        });
        if !self.toasts.is_empty() {
            ctx.request_repaint_after(std::time::Duration::from_millis(400));
        }

        let vpn_st = self.vpn.status();
        if !vpn_st.kill_switch {
            self.kill_switch_banner_dismissed = false;
        }
        let show_app_update = self.update_available.is_some() && !self.update_banner_dismissed;
        let show_ovpn_update = self.ovpn_available.is_some()
            && !self.ovpn_banner_dismissed
            && vpn_st.openvpn_found;
        let show_kill_switch = vpn_st.kill_switch
            && vpn_st.state != VpnConnectionState::Connecting
            && !self.kill_switch_banner_dismissed;

        if !show_app_update && !show_ovpn_update && !show_kill_switch && self.toasts.is_empty() {
            return;
        }

        let card_w = 272.0_f32;
        let mut do_download_update = false;
        let mut do_install_update: Option<PathBuf> = None;
        let mut do_download_ovpn = false;
        let mut do_install_ovpn: Option<PathBuf> = None;
        let mut do_open_vpn_settings = false;
        let mut dismiss_toast_id: Option<u64> = None;

        egui::Area::new(egui::Id::new("bottom_right_notifications"))
            .anchor(egui::Align2::RIGHT_BOTTOM, Vec2::new(-18.0, -18.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                ui.set_width(card_w);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;

                    // 1. Nightfeed App Update card
                    if show_app_update {
                        if let Some(info) = self.update_available.clone() {
                            Frame::none()
                                .fill(Color32::from_rgb(31, 26, 17))
                                .rounding(Rounding::same(10.0))
                                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(98, 80, 38)))
                                .shadow(Shadow {
                                    offset: Vec2::new(0.0, 8.0),
                                    blur: 22.0,
                                    spread: 0.0,
                                    color: Color32::from_black_alpha(150),
                                })
                                .inner_margin(egui::Margin::symmetric(14.0, 12.0))
                                .show(ui, |ui| {
                                    ui.set_width(card_w - 28.0);
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(format!("Update {}", info.version))
                                                .family(font_bold())
                                                .size(13.5)
                                                .color(GOLD),
                                        );
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            if small_ghost_btn(ui, "✕").clicked() {
                                                self.update_banner_dismissed = true;
                                            }
                                        });
                                    });
                                    ui.add_space(4.0);
                                    if let Some(ref inst) = self.update_installer_path {
                                        ui.label(
                                            RichText::new("Ready to install.")
                                                .size(12.5)
                                                .color(TEXT_PRIMARY),
                                        );
                                        ui.add_space(8.0);
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new("Restart & install")
                                                        .family(font_bold())
                                                        .size(12.5)
                                                        .color(GOLD_INK),
                                                )
                                                .fill(GOLD)
                                                .stroke(Stroke::NONE)
                                                .rounding(Rounding::same(6.0))
                                                .min_size(Vec2::new(ui.available_width(), 32.0)),
                                            )
                                            .clicked()
                                        {
                                            do_install_update = Some(inst.clone());
                                        }
                                    } else if self.update_downloading {
                                        let pct = self.update_progress.unwrap_or(0);
                                        ui.label(
                                            RichText::new(format!("Downloading… {}%", pct))
                                                .size(12.5)
                                                .color(TEXT_SECONDARY),
                                        );
                                        ui.add_space(6.0);
                                        slim_progress(ui, pct as f32 / 100.0, card_w - 28.0);
                                    } else {
                                        let sub = self
                                            .update_error
                                            .as_deref()
                                            .unwrap_or("A new version is available.");
                                        let col = if self.update_error.is_some() {
                                            WARN_RED
                                        } else {
                                            TEXT_SECONDARY
                                        };
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(sub).size(12.0).color(col),
                                            )
                                            .wrap(),
                                        );
                                        ui.add_space(8.0);
                                        let btn_lbl = if self.update_error.is_some() {
                                            "Retry download"
                                        } else {
                                            "Download update"
                                        };
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new(btn_lbl)
                                                        .family(font_bold())
                                                        .size(12.5)
                                                        .color(GOLD_INK),
                                                )
                                                .fill(GOLD)
                                                .stroke(Stroke::NONE)
                                                .rounding(Rounding::same(6.0))
                                                .min_size(Vec2::new(ui.available_width(), 32.0)),
                                            )
                                            .clicked()
                                        {
                                            do_download_update = true;
                                        }
                                    }
                                });
                        }
                    }

                    // 2. OpenVPN Update card
                    if show_ovpn_update {
                        if let Some(ovpn_info) = self.ovpn_available.clone() {
                            Frame::none()
                                .fill(Color32::from_rgb(31, 26, 17))
                                .rounding(Rounding::same(10.0))
                                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(98, 80, 38)))
                                .shadow(Shadow {
                                    offset: Vec2::new(0.0, 8.0),
                                    blur: 22.0,
                                    spread: 0.0,
                                    color: Color32::from_black_alpha(150),
                                })
                                .inner_margin(egui::Margin::symmetric(14.0, 12.0))
                                .show(ui, |ui| {
                                    ui.set_width(card_w - 28.0);
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(format!("OpenVPN {}", ovpn_info.version))
                                                .family(font_bold())
                                                .size(13.5)
                                                .color(GOLD),
                                        );
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            if small_ghost_btn(ui, "✕").clicked() {
                                                self.ovpn_banner_dismissed = true;
                                            }
                                        });
                                    });
                                    ui.add_space(4.0);
                                    if let Some(ref msi) = self.ovpn_installer_path {
                                        ui.label(
                                            RichText::new("Ready to install.")
                                                .size(12.5)
                                                .color(TEXT_PRIMARY),
                                        );
                                        ui.add_space(8.0);
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new("Install OpenVPN")
                                                        .family(font_bold())
                                                        .size(12.5)
                                                        .color(GOLD_INK),
                                                )
                                                .fill(GOLD)
                                                .stroke(Stroke::NONE)
                                                .rounding(Rounding::same(6.0))
                                                .min_size(Vec2::new(ui.available_width(), 32.0)),
                                            )
                                            .clicked()
                                        {
                                            do_install_ovpn = Some(msi.clone());
                                        }
                                    } else if self.ovpn_downloading {
                                        let pct = self.ovpn_progress.unwrap_or(0);
                                        ui.label(
                                            RichText::new(format!("Downloading… {}%", pct))
                                                .size(12.5)
                                                .color(TEXT_SECONDARY),
                                        );
                                        ui.add_space(6.0);
                                        slim_progress(ui, pct as f32 / 100.0, card_w - 28.0);
                                    } else {
                                        let installed_txt = vpn_st
                                            .openvpn_version
                                            .as_deref()
                                            .map(|v| format!("Update available (installed: v{}).", v))
                                            .unwrap_or_else(|| "A new OpenVPN version is available.".into());
                                        let sub = self.ovpn_error.as_deref().unwrap_or(&installed_txt);
                                        let col = if self.ovpn_error.is_some() {
                                            WARN_RED
                                        } else {
                                            TEXT_SECONDARY
                                        };
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(sub).size(12.0).color(col),
                                            )
                                            .wrap(),
                                        );
                                        ui.add_space(8.0);
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new("Download OpenVPN")
                                                        .family(font_bold())
                                                        .size(12.5)
                                                        .color(GOLD_INK),
                                                )
                                                .fill(GOLD)
                                                .stroke(Stroke::NONE)
                                                .rounding(Rounding::same(6.0))
                                                .min_size(Vec2::new(ui.available_width(), 32.0)),
                                            )
                                            .clicked()
                                        {
                                            do_download_ovpn = true;
                                        }
                                    }
                                });
                        }
                    }

                    // 3. VPN Kill Switch card
                    if show_kill_switch {
                        Frame::none()
                            .fill(Color32::from_rgb(38, 19, 21))
                            .rounding(Rounding::same(10.0))
                            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(102, 44, 48)))
                            .shadow(Shadow {
                                offset: Vec2::new(0.0, 8.0),
                                blur: 22.0,
                                spread: 0.0,
                                color: Color32::from_black_alpha(150),
                            })
                            .inner_margin(egui::Margin::symmetric(14.0, 11.0))
                            .show(ui, |ui| {
                                ui.set_width(card_w - 28.0);
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new("VPN kill switch")
                                            .family(font_bold())
                                            .size(13.0)
                                            .color(WARN_RED),
                                    );
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if small_ghost_btn(ui, "✕").clicked() {
                                            self.kill_switch_banner_dismissed = true;
                                        }
                                    });
                                });
                                ui.add_space(4.0);
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(
                                            "Torrents are paused until OpenVPN reconnects.",
                                        )
                                        .size(12.0)
                                        .color(TEXT_SECONDARY),
                                    )
                                    .wrap(),
                                );
                                ui.add_space(8.0);
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new("Open Settings")
                                                .family(font_semibold())
                                                .size(12.0)
                                                .color(TEXT_PRIMARY),
                                        )
                                        .fill(BG_CARD)
                                        .stroke(Stroke::new(1.0_f32, BORDER_STRONG))
                                        .rounding(Rounding::same(6.0))
                                        .min_size(Vec2::new(ui.available_width(), 28.0)),
                                    )
                                    .clicked()
                                {
                                    do_open_vpn_settings = true;
                                }
                            });
                    }

                    // 4. Auto-expiring Toasts
                    for t in self.toasts.clone() {
                        let (fg, bg, bdr) = if t.is_err {
                            (
                                WARN_RED,
                                Color32::from_rgb(40, 20, 22),
                                Color32::from_rgb(98, 44, 48),
                            )
                        } else {
                            (
                                OK_GREEN,
                                Color32::from_rgb(20, 34, 25),
                                Color32::from_rgb(42, 86, 56),
                            )
                        };
                        Frame::none()
                            .fill(bg)
                            .rounding(Rounding::same(9.0))
                            .stroke(Stroke::new(1.0_f32, bdr))
                            .shadow(Shadow {
                                offset: Vec2::new(0.0, 6.0),
                                blur: 18.0,
                                spread: 0.0,
                                color: Color32::from_black_alpha(140),
                            })
                            .inner_margin(egui::Margin::symmetric(12.0, 9.0))
                            .show(ui, |ui| {
                                ui.set_width(card_w - 24.0);
                                ui.horizontal(|ui| {
                                    ui.allocate_ui_with_layout(
                                        Vec2::new(card_w - 52.0, 0.0),
                                        Layout::top_down(Align::Min),
                                        |ui| {
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(&t.message)
                                                        .family(font_semibold())
                                                        .size(12.5)
                                                        .color(fg),
                                                )
                                                .wrap(),
                                            );
                                        },
                                    );
                                    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                                        if small_ghost_btn(ui, "✕").clicked() {
                                            dismiss_toast_id = Some(t.id);
                                        }
                                    });
                                });
                            });
                    }
                });
            });

        if let Some(tid) = dismiss_toast_id {
            self.toasts.retain(|t| t.id != tid);
        }
        if do_download_update {
            self.download_update(ctx);
        }
        if let Some(installer) = do_install_update {
            self.flush_state_before_exit();
            self.vpn.disconnect();
            if let Err(e) = updater::launch_installer_and_exit(&installer) {
                self.set_toast(format!("Install launch failed: {}", e), true);
            }
        }
        if do_download_ovpn {
            self.download_openvpn_update(ctx);
        }
        if let Some(msi) = do_install_ovpn {
            self.vpn.disconnect();
            match vpn::launch_openvpn_installer(&msi) {
                Ok(()) => self.set_toast(
                    "OpenVPN installer launched — follow the setup wizard, then click Re-detect",
                    false,
                ),
                Err(e) => self.set_toast(format!("Could not launch OpenVPN installer: {}", e), true),
            }
        }
        if do_open_vpn_settings {
            self.tab = Tab::Settings;
            self.settings_section = SettingsSection::Vpn;
        }
    }

    fn render_torrent_search_modal(&mut self, ctx: &egui::Context) {
        let Some(ctx_info) = self.torrent_search_ctx.clone() else {
            return;
        };
        let title = match &ctx_info {
            TorrentSearchContext::Episode {
                show,
                season,
                episode,
                ..
            } => format!("Select torrent — {} S{:02}E{:02}", show.name, season, episode),
            TorrentSearchContext::Movie { movie } => format!("Select torrent — {}", movie.title),
        };

        let mut close_panel = false;
        let mut chosen: Option<SearchResult> = None;

        // Dimmed backdrop scrim
        let screen = ctx.screen_rect();
        egui::Area::new(egui::Id::new("torrent_modal_backdrop"))
            .fixed_pos(screen.min)
            .order(egui::Order::Middle)
            .show(ctx, |ui| {
                let (_, resp) = ui.allocate_exact_size(screen.size(), egui::Sense::click());
                ui.painter()
                    .rect_filled(screen, Rounding::ZERO, Color32::from_black_alpha(175));
                if resp.clicked() {
                    close_panel = true;
                }
            });

        let modal_w = (screen.width() - 96.0).clamp(680.0, 1000.0);
        egui::Window::new(&title)
            .id(egui::Id::new("torrent_picker_modal"))
            .title_bar(false)
            .resizable(false)
            .collapsible(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .fixed_size(Vec2::new(modal_w, 520.0))
            .order(egui::Order::Foreground)
            .frame(
                Frame::none()
                    .fill(BG_CARD)
                    .rounding(Rounding::same(12.0))
                    .stroke(Stroke::new(1.0_f32, BORDER_STRONG))
                    .shadow(Shadow {
                        offset: Vec2::new(0.0, 18.0),
                        blur: 40.0,
                        spread: 0.0,
                        color: Color32::from_black_alpha(190),
                    })
                    .inner_margin(0.0),
            )
            .show(ctx, |ui| {
                ui.set_width(modal_w);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    // Modal header
                    Frame::none()
                        .fill(BG_TABLE_HEAD)
                        .rounding(Rounding {
                            nw: 12.0,
                            ne: 12.0,
                            sw: 0.0,
                            se: 0.0,
                        })
                        .inner_margin(egui::Margin::symmetric(20.0, 14.0))
                        .show(ui, |ui| {
                            ui.set_width(modal_w - 40.0);
                            ui.horizontal(|ui| {
                                ui.label(text_bold(&title, 16.0));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ghost_btn(ui, "✕ Close").clicked() {
                                        close_panel = true;
                                    }
                                });
                            });
                        });
                    divider(ui);

                    Frame::none()
                        .inner_margin(egui::Margin::symmetric(20.0, 14.0))
                        .show(ui, |ui| {
                            ui.set_width(modal_w - 40.0);
                            if self.torrent_searching {
                                ui.add_space(40.0);
                                ui.vertical_centered(|ui| {
                                    ui.label(text_semibold("Searching enabled torrent indexers…", 14.5));
                                    ui.add_space(6.0);
                                    ui.label(text_dim("Querying indexers in parallel and filtering results", 12.5));
                                });
                            } else if self.torrent_results.is_empty() {
                                ui.add_space(40.0);
                                ui.vertical_centered(|ui| {
                                    ui.label(text_semibold("No matching torrents found", 15.0));
                                    ui.add_space(6.0);
                                    ui.label(text_dim("Try enabling additional indexers in Settings or checking blocklists.", 12.5));
                                });
                            } else {
                                // Pixel-exact aligned column header + rows
                                let inner_w = modal_w - 40.0;
                                let gap = 10.0_f32;
                                let w_res = 62.0_f32;
                                let w_size = 76.0_f32;
                                let w_seeds = 56.0_f32;
                                let w_added = 86.0_f32;
                                let w_src = 92.0_f32;
                                let w_act = 66.0_f32;
                                let w_title = (inner_w - w_res - w_size - w_seeds - w_added - w_src - w_act - gap * 6.0)
                                    .max(180.0);

                                let x_res = 0.0;
                                let x_title = x_res + w_res + gap;
                                let x_size = x_title + w_title + gap;
                                let x_seeds = x_size + w_size + gap;
                                let x_added = x_seeds + w_seeds + gap;
                                let x_src = x_added + w_added + gap;
                                let x_act = x_src + w_src + gap;

                                let col_r = |base: egui::Rect, dx: f32, w: f32| {
                                    egui::Rect::from_min_size(
                                        egui::pos2(base.left() + dx, base.top()),
                                        Vec2::new(w, base.height()),
                                    )
                                };

                                let (hdr_r, _) =
                                    ui.allocate_exact_size(Vec2::new(inner_w, 26.0), egui::Sense::hover());
                                for (dx, w, lbl, right_align) in [
                                    (x_res, w_res, "RES", false),
                                    (x_title, w_title, "RELEASE", false),
                                    (x_size, w_size, "SIZE", false),
                                    (x_seeds, w_seeds, "SEEDS", false),
                                    (x_added, w_added, "ADDED", false),
                                    (x_src, w_src, "SOURCE", false),
                                    (x_act, w_act, "GET", true),
                                ] {
                                    ui.allocate_new_ui(
                                        egui::UiBuilder::new().max_rect(col_r(hdr_r, dx, w)),
                                        |ui| {
                                            if right_align {
                                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                    field_label(ui, lbl);
                                                });
                                            } else {
                                                ui.horizontal_centered(|ui| {
                                                    field_label(ui, lbl);
                                                });
                                            }
                                        },
                                    );
                                }
                                divider(ui);

                                ScrollArea::vertical().max_height(395.0).show(ui, |ui| {
                                    for (idx, r) in self.torrent_results.iter().enumerate() {
                                        let (row_r, row_resp) = ui.allocate_exact_size(
                                            Vec2::new(inner_w, 40.0),
                                            egui::Sense::hover(),
                                        );
                                        if row_resp.hovered() {
                                            ui.painter().rect_filled(
                                                row_r,
                                                Rounding::same(5.0),
                                                BG_ROW_HOVER,
                                            );
                                        } else if idx % 2 == 1 {
                                            ui.painter().rect_filled(
                                                row_r,
                                                Rounding::ZERO,
                                                Color32::from_rgb(26, 27, 33),
                                            );
                                        }
                                        ui.allocate_new_ui(
                                            egui::UiBuilder::new().max_rect(col_r(row_r, x_res, w_res)),
                                            |ui| {
                                                ui.horizontal_centered(|ui| {
                                                    badge(
                                                        ui,
                                                        r.resolution.as_deref().unwrap_or("SD"),
                                                        if r.resolution.is_some() { "gold" } else { "ignored" },
                                                    );
                                                });
                                            },
                                        );
                                        ui.allocate_new_ui(
                                            egui::UiBuilder::new().max_rect(col_r(row_r, x_title, w_title)),
                                            |ui| {
                                                ui.horizontal_centered(|ui| {
                                                    ui.add(
                                                        egui::Label::new(text_semibold(&r.title, 12.5))
                                                            .truncate(),
                                                    );
                                                });
                                            },
                                        );
                                        ui.allocate_new_ui(
                                            egui::UiBuilder::new().max_rect(col_r(row_r, x_size, w_size)),
                                            |ui| {
                                                ui.horizontal_centered(|ui| {
                                                    ui.label(text_mono(fmt_bytes(r.size), 12.0, TEXT_SECONDARY));
                                                });
                                            },
                                        );
                                        ui.allocate_new_ui(
                                            egui::UiBuilder::new().max_rect(col_r(row_r, x_seeds, w_seeds)),
                                            |ui| {
                                                ui.horizontal_centered(|ui| {
                                                    let col = if r.seeders >= 10 {
                                                        OK_GREEN
                                                    } else if r.seeders >= 3 {
                                                        GOLD
                                                    } else {
                                                        WARN_RED
                                                    };
                                                    ui.label(text_mono(r.seeders.to_string(), 12.0, col));
                                                });
                                            },
                                        );
                                        ui.allocate_new_ui(
                                            egui::UiBuilder::new().max_rect(col_r(row_r, x_added, w_added)),
                                            |ui| {
                                                ui.horizontal_centered(|ui| {
                                                    ui.label(text_mono(
                                                        fmt_torrent_added(r.published_at),
                                                        11.5,
                                                        TEXT_MUTED,
                                                    ));
                                                });
                                            },
                                        );
                                        ui.allocate_new_ui(
                                            egui::UiBuilder::new().max_rect(col_r(row_r, x_src, w_src)),
                                            |ui| {
                                                ui.horizontal_centered(|ui| {
                                                    ui.label(text_muted(&r.source, 11.5));
                                                });
                                            },
                                        );
                                        ui.allocate_new_ui(
                                            egui::UiBuilder::new().max_rect(col_r(row_r, x_act, w_act)),
                                            |ui| {
                                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                    if small_primary_btn(ui, "Get").clicked() {
                                                        chosen = Some(r.clone());
                                                    }
                                                });
                                            },
                                        );
                                        divider(ui);
                                    }
                                });
                            }
                        });
                });
            });

        if let Some(pick) = chosen {
            let candidates: Vec<TorrentCandidate> = self
                .torrent_results
                .iter()
                .map(|r| TorrentCandidate {
                    magnet: r.magnet.clone(),
                    info_hash: Some(r.info_hash.clone()),
                    title: Some(r.title.clone()),
                })
                .collect();
            match ctx_info {
                TorrentSearchContext::Episode {
                    show,
                    season,
                    episode,
                    episode_title,
                } => {
                    let root = self
                        .data
                        .settings
                        .library_roots
                        .first()
                        .cloned()
                        .unwrap_or_else(|| self.data.settings.library_root.clone());
                    if root.trim().is_empty() {
                        self.set_toast("Set a TV folder in Settings first", true);
                    } else {
                        let quality =
                            QualityRules::for_episode(&self.data.settings, Some(&show)).manual_override();
                        self.launch_download_request(StartDownloadRequest {
                            magnet: pick.magnet,
                            target: DownloadTarget::Episode {
                                show,
                                season,
                                episode,
                                episode_title,
                                library_root: root,
                            },
                            quality,
                            candidates,
                            tried_hashes: Vec::new(),
                            resume_work_dir: None,
                            torrent_bytes: None,
                            source_torrent_file: None,
                        });
                        self.set_toast(format!("Started: {}", pick.title), false);
                        close_panel = true;
                        self.tab = Tab::Downloads;
                    }
                }
                TorrentSearchContext::Movie { movie } => {
                    let root = self
                        .data
                        .settings
                        .movie_library_roots
                        .first()
                        .cloned()
                        .unwrap_or_else(|| self.data.settings.movie_library_root.clone());
                    if root.trim().is_empty() {
                        self.set_toast("Set a Movie folder in Settings first", true);
                    } else {
                        let quality =
                            QualityRules::for_movie(&self.data.settings, Some(&movie)).manual_override();
                        self.launch_download_request(StartDownloadRequest {
                            magnet: pick.magnet,
                            target: DownloadTarget::Movie {
                                movie,
                                movie_root: root,
                            },
                            quality,
                            candidates,
                            tried_hashes: Vec::new(),
                            resume_work_dir: None,
                            torrent_bytes: None,
                            source_torrent_file: None,
                        });
                        self.set_toast(format!("Started: {}", pick.title), false);
                        close_panel = true;
                        self.tab = Tab::Downloads;
                    }
                }
            }
        }
        if close_panel {
            self.torrent_search_ctx = None;
            self.torrent_results.clear();
        }
    }

    fn render_library(&mut self, ui: &mut Ui) {
        if let Some(show_id) = self.selected_show_id {
            self.render_show_detail(ui, show_id);
            return;
        }

        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(text_bold("TV Library", 26.0));
                ui.label(text_dim(format!("{} shows tracked", self.data.shows.len()), 13.0));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(
                        !self.hunting,
                        egui::Button::new(
                            RichText::new(if self.hunting { "Hunting…" } else { "Auto-hunt" })
                                .family(font_semibold())
                                .size(13.0)
                                .color(GOLD_INK),
                        )
                        .fill(GOLD)
                        .stroke(Stroke::new(1.0_f32, GOLD))
                        .rounding(Rounding::same(7.0)),
                    )
                    .clicked()
                {
                    let ctx = ui.ctx().clone();
                    self.start_auto_hunt(&ctx);
                }
                if self.refreshing_all {
                    ui.label(
                        RichText::new(format!(
                            "Refreshing {}/{}…",
                            self.refresh_progress.0, self.refresh_progress.1
                        ))
                        .family(font_semibold())
                        .color(GOLD),
                    );
                } else if soft_btn(ui, "Refresh all").clicked() {
                    let ctx = ui.ctx().clone();
                    self.start_refresh_all(&ctx);
                }
                if self.scanning_disks {
                    ui.label(text_dim("Scanning disks…", 12.5));
                } else if soft_btn(ui, "Scan disks").clicked() {
                    let ctx = ui.ctx().clone();
                    self.start_local_disk_scan(&ctx, true);
                }
                if soft_btn(ui, "Scan folders…").clicked() {
                    self.open_folder_scan_modal(ScanScope::Tv);
                }
            });
        });
        ui.add_space(12.0);

        let mut tv_do_search = false;
        let mut tv_clear_results = false;
        let mut tv_open_id: Option<i64> = None;
        let mut tv_add_show: Option<TvSearchResult> = None;

        card(ui, |ui| {
            let row_w = ui.available_width();
            ui.allocate_ui_with_layout(
                Vec2::new(row_w, 34.0),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.label(text_semibold("Add show", 13.5));
                    ui.add_space(4.0);
                    let input_w = (ui.available_width() - 180.0).max(200.0);
                    let resp = ui.add(input_singleline(
                        &mut self.tv_search_input,
                        "Search TVMaze shows…",
                        input_w,
                    ));
                    let enter =
                        resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if (primary_btn(
                        ui,
                        if self.tv_searching {
                            "Searching…"
                        } else {
                            "Search"
                        },
                    )
                    .clicked()
                        || enter)
                        && !self.tv_searching
                    {
                        tv_do_search = true;
                    }
                    if !self.tv_search_results.is_empty() && ghost_btn(ui, "Clear").clicked() {
                        tv_clear_results = true;
                    }
                },
            );

            if !self.tv_search_results.is_empty() {
                ui.add_space(10.0);
                let results = self.tv_search_results.clone();
                ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
                    for r in results {
                        let tracked = self.data.shows.iter().any(|s| s.tmdb_id == r.id);
                        ui.horizontal(|ui| {
                            self.draw_poster(
                                ui,
                                r.poster_url.as_deref(),
                                Vec2::new(40.0, 60.0),
                                false,
                            );
                            ui.add_space(6.0);
                            ui.vertical(|ui| {
                                ui.label(text_semibold(&r.name, 14.0));
                                let meta = format!(
                                    "{}{}",
                                    r.first_air_date.as_deref().unwrap_or("—"),
                                    if r.status.is_empty() {
                                        String::new()
                                    } else {
                                        format!(" · {}", r.status)
                                    }
                                );
                                ui.label(text_dim(meta, 12.0));
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if tracked {
                                    if soft_btn(ui, "Open").clicked() {
                                        tv_open_id = Some(r.id);
                                    }
                                } else if primary_btn(ui, "+ Add").clicked() {
                                    tv_add_show = Some(r.clone());
                                }
                            });
                        });
                        divider(ui);
                    }
                });
            }
        });

        if tv_do_search {
            let ctx = ui.ctx().clone();
            self.start_tv_search(&ctx);
        }
        if tv_clear_results {
            self.tv_search_results.clear();
        }
        if let Some(id) = tv_open_id {
            self.selected_show_id = Some(id);
        }
        if let Some(show_hit) = tv_add_show {
            self.pending_add_show = Some(show_hit);
        }

        ui.add_space(12.0);

        ui.horizontal(|ui| {
            ui.add(input_singleline(
                &mut self.lib_query,
                "Filter library…",
                260.0,
            ));
            ui.add_space(6.0);
            for (f, lbl) in [
                (LibraryFilter::All, "All"),
                (LibraryFilter::Missing, "Missing"),
                (LibraryFilter::Downloaded, "Downloaded"),
                (LibraryFilter::Paused, "Paused"),
            ] {
                if filter_pill(ui, self.lib_filter == f, lbl).clicked() {
                    self.lib_filter = f;
                }
            }
        });
        ui.add_space(14.0);

        let q = self.lib_query.trim().to_ascii_lowercase();
        let filtered: Vec<Show> = self
            .data
            .shows
            .iter()
            .filter(|s| {
                if !q.is_empty() && !s.name.to_ascii_lowercase().contains(&q) {
                    return false;
                }
                match self.lib_filter {
                    LibraryFilter::All => true,
                    LibraryFilter::Missing => s.missing_count() > 0,
                    LibraryFilter::Downloaded => s.downloaded_count() > 0 && s.missing_count() == 0,
                    LibraryFilter::Paused => s.monitored == Some(false),
                }
            })
            .cloned()
            .collect();

        // Bulk action bar when 1+ TV shows are checked
        if !self.selected_shows_bulk.is_empty() {
            let sel_cnt = self.selected_shows_bulk.len();
            let vis_ids: Vec<i64> = filtered.iter().map(|s| s.tmdb_id).collect();
            let mut bulk_act: Option<&'static str> = None;
            card(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(text_semibold(
                        format!("{} selected · {} visible", sel_cnt, vis_ids.len()),
                        13.0,
                    ));
                    ui.add_space(6.0);
                    if small_soft_btn(ui, "Select all visible").clicked() {
                        for id in &vis_ids {
                            self.selected_shows_bulk.insert(*id);
                        }
                    }
                    if small_ghost_btn(ui, "Clear").clicked() {
                        self.selected_shows_bulk.clear();
                    }
                    ui.add_space(8.0);
                    if small_soft_btn(ui, "Pause monitoring").clicked() {
                        bulk_act = Some("pause");
                    }
                    if small_soft_btn(ui, "Resume monitoring").clicked() {
                        bulk_act = Some("resume");
                    }
                    if small_soft_btn(ui, "Ignore missing").clicked() {
                        bulk_act = Some("ignore_missing");
                    }
                    if small_soft_btn(ui, "Want ignored").clicked() {
                        bulk_act = Some("want_ignored");
                    }
                    if danger_btn(ui, "Remove").clicked() {
                        bulk_act = Some("remove");
                    }
                });
            });
            ui.add_space(10.0);
            if let Some(act) = bulk_act {
                let ids: HashSet<i64> = self.selected_shows_bulk.clone();
                match act {
                    "pause" => {
                        for s in &mut self.data.shows {
                            if ids.contains(&s.tmdb_id) {
                                s.monitored = Some(false);
                            }
                        }
                        self.persist();
                        self.set_toast(format!("Paused monitoring on {} show(s)", ids.len()), false);
                    }
                    "resume" => {
                        for s in &mut self.data.shows {
                            if ids.contains(&s.tmdb_id) {
                                s.monitored = Some(true);
                            }
                        }
                        self.persist();
                        self.set_toast(format!("Resumed monitoring on {} show(s)", ids.len()), false);
                    }
                    "ignore_missing" => {
                        let mut n = 0usize;
                        for s in &mut self.data.shows {
                            if !ids.contains(&s.tmdb_id) {
                                continue;
                            }
                            for se in &mut s.seasons {
                                for ep in &mut se.episodes {
                                    if ep.status == "missing" || ep.status == "aired" {
                                        ep.status = "ignored".into();
                                        self.data.episode_overrides.insert(
                                            episode_key(s.tmdb_id, ep.season_number, ep.episode_number),
                                            "ignored".into(),
                                        );
                                        n += 1;
                                    }
                                }
                            }
                        }
                        self.persist();
                        self.set_toast(format!("Marked {} missing episode(s) as Ignored", n), false);
                    }
                    "want_ignored" => {
                        let mut n = 0usize;
                        for s in &mut self.data.shows {
                            if !ids.contains(&s.tmdb_id) {
                                continue;
                            }
                            for se in &mut s.seasons {
                                for ep in &mut se.episodes {
                                    if ep.status == "ignored" {
                                        ep.status = "missing".into();
                                        self.data.episode_overrides.insert(
                                            episode_key(s.tmdb_id, ep.season_number, ep.episode_number),
                                            "missing".into(),
                                        );
                                        n += 1;
                                    }
                                }
                            }
                        }
                        self.persist();
                        self.set_toast(format!("Marked {} ignored episode(s) as Missing", n), false);
                    }
                    "remove" => {
                        self.data.shows.retain(|s| !ids.contains(&s.tmdb_id));
                        self.selected_shows_bulk.clear();
                        self.persist();
                        self.set_toast(
                            format!("Removed {} show(s) from Nightfeed (files kept)", ids.len()),
                            false,
                        );
                    }
                    _ => {}
                }
            }
        }

        if filtered.is_empty() {
            card(ui, |ui| {
                ui.label(text_dim("No matching shows in your library.", 13.5));
            });
            return;
        }

        let gap = 16.0_f32;
        let avail = (ui.available_width() - 14.0).max(160.0);
        let cols = ((avail + gap) / (168.0 + gap)).floor().max(2.0) as usize;
        let card_w = ((avail - gap * (cols.saturating_sub(1)) as f32) / cols as f32)
            .clamp(148.0, 210.0)
            .floor();
        let poster_h = (card_w * 1.48).round();

        ScrollArea::vertical().show(ui, |ui| {
            for row in filtered.chunks(cols) {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    for show in row {
                        let missing = show.missing_count();
                        let dl_cnt = show.downloaded_count();
                        let tot_cnt = show.total_episodes();
                        let frac = if tot_cnt > 0 {
                            (dl_cnt as f32 / tot_cnt as f32).clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        let paused = show.monitored == Some(false);

                        let is_selected = self.selected_shows_bulk.contains(&show.tmdb_id);
                        let card_border = if is_selected { GOLD } else { BORDER };
                        let frame_resp = Frame::none()
                            .fill(BG_CARD)
                            .rounding(Rounding::same(10.0))
                            .stroke(Stroke::new(if is_selected { 1.5_f32 } else { 1.0_f32 }, card_border))
                            .shadow(Shadow {
                                offset: Vec2::new(0.0, 6.0),
                                blur: 16.0,
                                spread: 0.0,
                                color: Color32::from_black_alpha(85),
                            })
                            .inner_margin(0.0)
                            .show(ui, |ui| {
                                ui.set_width(card_w);
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 0.0;
                                    let p_resp = self.draw_poster_rounded(
                                        ui,
                                        show.poster_path.as_deref(),
                                        Vec2::new(card_w, poster_h),
                                        false,
                                        Rounding {
                                            nw: 10.0,
                                            ne: 10.0,
                                            sw: 0.0,
                                            se: 0.0,
                                        },
                                    );
                                    let p_rect = p_resp.rect;
                                    // Top-left bulk selection checkbox pill
                                    let cb_rect = egui::Rect::from_min_size(
                                        egui::pos2(p_rect.left() + 8.0, p_rect.top() + 8.0),
                                        Vec2::new(20.0, 20.0),
                                    );
                                    let cb_resp = ui.interact(
                                        cb_rect,
                                        ui.make_persistent_id(("tv_sel_cb", show.tmdb_id)),
                                        egui::Sense::click(),
                                    );
                                    if is_selected || cb_resp.hovered() || p_resp.hovered() || !self.selected_shows_bulk.is_empty() {
                                        let cb_bg = if is_selected {
                                            GOLD
                                        } else {
                                            Color32::from_rgba_unmultiplied(18, 19, 24, 210)
                                        };
                                        ui.painter().rect(
                                            cb_rect,
                                            Rounding::same(5.0),
                                            cb_bg,
                                            Stroke::new(1.0_f32, if is_selected { GOLD } else { BORDER_STRONG }),
                                        );
                                        if is_selected {
                                            ui.painter().text(
                                                cb_rect.center(),
                                                egui::Align2::CENTER_CENTER,
                                                "✓",
                                                egui::FontId::new(12.0, font_bold()),
                                                GOLD_INK,
                                            );
                                        }
                                    }
                                    let cb_clicked = cb_resp.clicked();
                                    // Subtle bottom vignette blending artwork cleanly into card footer
                                    let vig_rect = egui::Rect::from_min_max(
                                        egui::pos2(p_rect.left(), p_rect.bottom() - 40.0),
                                        p_rect.right_bottom(),
                                    );
                                    paint_vertical_gradient(
                                        ui.painter(),
                                        vig_rect,
                                        Color32::from_rgba_unmultiplied(22, 23, 28, 0),
                                        Color32::from_rgba_unmultiplied(22, 23, 28, 225),
                                    );
                                    // Crisp 3px completion track along the bottom edge of the poster
                                    if tot_cnt > 0 {
                                        let track = egui::Rect::from_min_size(
                                            egui::pos2(p_rect.left(), p_rect.bottom() - 3.0),
                                            Vec2::new(p_rect.width(), 3.0),
                                        );
                                        ui.painter().rect_filled(
                                            track,
                                            Rounding::ZERO,
                                            Color32::from_black_alpha(150),
                                        );
                                        if frac > 0.0 {
                                            let bar = egui::Rect::from_min_size(
                                                track.min,
                                                Vec2::new((track.width() * frac).max(3.0), 3.0),
                                            );
                                            let bar_col = if missing == 0 && dl_cnt >= tot_cnt {
                                                OK_GREEN
                                            } else {
                                                GOLD
                                            };
                                            ui.painter().rect_filled(bar, Rounding::ZERO, bar_col);
                                        }
                                    }
                                    // Floating top-right glass badge for missing episodes
                                    if !paused && missing > 0 {
                                        let badge_txt = format!("{} missing", missing);
                                        let galley = ui.painter().layout_no_wrap(
                                            badge_txt,
                                            egui::FontId::new(10.0, font_semibold()),
                                            WARN_RED,
                                        );
                                        let bw = galley.size().x + 14.0;
                                        let bh = 20.0;
                                        let b_rect = egui::Rect::from_min_size(
                                            egui::pos2(p_rect.right() - bw - 8.0, p_rect.top() + 8.0),
                                            Vec2::new(bw, bh),
                                        );
                                        ui.painter().rect_filled(
                                            b_rect,
                                            Rounding::same(99.0),
                                            Color32::from_rgba_unmultiplied(28, 14, 16, 220),
                                        );
                                        ui.painter().rect_stroke(
                                            b_rect,
                                            Rounding::same(99.0),
                                            Stroke::new(1.0_f32, Color32::from_rgb(120, 52, 56)),
                                        );
                                        ui.painter().galley(
                                            egui::pos2(
                                                b_rect.left() + 7.0,
                                                b_rect.center().y - galley.size().y * 0.5,
                                            ),
                                            galley,
                                            WARN_RED,
                                        );
                                    }

                                    Frame::none()
                                        .inner_margin(egui::Margin::symmetric(11.0, 10.0))
                                        .show(ui, |ui| {
                                            ui.set_width(card_w - 22.0);
                                            ui.vertical(|ui| {
                                                ui.spacing_mut().item_spacing.y = 4.0;
                                                ui.add(
                                                    egui::Label::new(text_semibold(&show.name, 13.5))
                                                        .truncate(),
                                                );
                                                let (dot_col, status_txt) = if paused {
                                                    (TEXT_MUTED, "Paused".into())
                                                } else if missing > 0 {
                                                    (WARN_RED, format!("{}/{} episodes", dl_cnt, tot_cnt))
                                                } else if dl_cnt == 1 {
                                                    (OK_GREEN, "1 episode".into())
                                                } else {
                                                    (OK_GREEN, format!("{} episodes", dl_cnt))
                                                };
                                                ui.horizontal(|ui| {
                                                    ui.spacing_mut().item_spacing.x = 5.0;
                                                    ui.label(RichText::new("●").size(8.5).color(dot_col));
                                                    ui.label(
                                                        RichText::new(status_txt)
                                                            .size(11.5)
                                                            .color(TEXT_SECONDARY),
                                                    );
                                                });
                                            });
                                        });
                                    (p_resp, cb_clicked)
                                })
                                .inner
                            });
                        let card_rect = frame_resp.response.rect;
                        let (p_resp, cb_clicked) = frame_resp.inner;
                        let clicked = p_resp.clicked()
                            || frame_resp.response.interact(egui::Sense::click()).clicked();
                        let hovered = p_resp.hovered() || frame_resp.response.hovered();
                        if hovered {
                            ui.painter().rect_stroke(
                                card_rect,
                                Rounding::same(10.0),
                                Stroke::new(1.5_f32, GOLD),
                            );
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        if cb_clicked || (clicked && !self.selected_shows_bulk.is_empty()) {
                            if !self.selected_shows_bulk.remove(&show.tmdb_id) {
                                self.selected_shows_bulk.insert(show.tmdb_id);
                            }
                        } else if clicked {
                            self.selected_show_id = Some(show.tmdb_id);
                            self.selected_season = show.seasons.last().map(|s| s.season_number);
                        }
                    }
                });
                ui.add_space(16.0);
            }
        });
    }

    fn render_show_detail(&mut self, ui: &mut Ui, show_id: i64) {
        let Some(show) = self.data.shows.iter().find(|s| s.tmdb_id == show_id).cloned() else {
            self.selected_show_id = None;
            return;
        };

        let mut remove_clicked = false;
        let mut refresh_clicked = false;
        let mut trailer_clicked = false;
        let mut toggle_monitor = false;
        let mut new_res: Option<String> = None;
        let mut new_min_res: Option<String> = None;
        let mut new_min_sizes: Option<(Option<u64>, Option<u64>, Option<u64>)> = None;
        let mut new_lib_path: Option<Option<String>> = None;
        let mut ep_override: Option<(i32, i32, String)> = None;
        let mut season_bulk_override: Option<(i32, String)> = None;
        let mut search_ep: Option<(i32, i32, String, bool)> = None;

        // Clean borderless top action bar
        ui.horizontal(|ui| {
            if ghost_btn(ui, "← Back to Library").clicked() {
                self.selected_show_id = None;
                self.torrent_search_ctx = None;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if danger_btn(ui, "Remove").clicked() {
                    remove_clicked = true;
                }
                let paused = show.monitored == Some(false);
                if soft_btn(ui, if paused { "Resume auto" } else { "Pause auto" }).clicked() {
                    toggle_monitor = true;
                }
                if soft_btn(ui, "Refresh metadata").clicked() {
                    refresh_clicked = true;
                }
                if soft_btn(ui, "Trailer").clicked() {
                    trailer_clicked = true;
                }
            });
        });
        ui.add_space(12.0);

        let downloaded = show.downloaded_count();
        let total_raw = show.total_episodes();
        let total = total_raw.max(1);
        let pct = downloaded as f32 / total as f32;
        let pct_int = (pct * 100.0).round() as i32;
        let paused = show.monitored == Some(false);
        let hero_tex = show
            .poster_path
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .and_then(|u| self.posters.get_or_request(ui.ctx(), u, true))
            .map(|t| (t.id(), t.size_vec2()));

        ScrollArea::vertical().show(ui, |ui| {
            // Cinematic Ambient-Artwork Hero Banner Card
            let hero_w = ui.available_width();
            Frame::none()
                .fill(BG_CARD)
                .rounding(Rounding::same(12.0))
                .stroke(Stroke::new(1.0_f32, BORDER))
                .shadow(Shadow {
                    offset: Vec2::new(0.0, 10.0),
                    blur: 28.0,
                    spread: 0.0,
                    color: Color32::from_black_alpha(110),
                })
                .inner_margin(0.0)
                .show(ui, |ui| {
                    ui.set_width(hero_w);
                    let backdrop_slot = ui.painter().add(egui::Shape::Noop);
                    let inner_resp = Frame::none()
                        .inner_margin(egui::Margin::symmetric(24.0, 22.0))
                        .show(ui, |ui| {
                            ui.set_width((hero_w - 48.0).max(200.0));
                            ui.horizontal_top(|ui| {
                                // Floating shadowed rounded poster
                                let (p_wrap, _) = ui.allocate_exact_size(
                                    Vec2::new(170.0, 255.0),
                                    egui::Sense::hover(),
                                );
                                ui.painter().rect_filled(
                                    p_wrap.translate(Vec2::new(0.0, 8.0)),
                                    Rounding::same(10.0),
                                    Color32::from_black_alpha(135),
                                );
                                ui.allocate_new_ui(egui::UiBuilder::new().max_rect(p_wrap), |ui| {
                                    self.draw_poster_rounded(
                                        ui,
                                        show.poster_path.as_deref(),
                                        Vec2::new(170.0, 255.0),
                                        true,
                                        Rounding::same(9.0),
                                    );
                                });
                                ui.painter().rect_stroke(
                                    p_wrap,
                                    Rounding::same(9.0),
                                    Stroke::new(1.0_f32, Color32::from_white_alpha(26)),
                                );

                                ui.add_space(24.0);
                                ui.vertical(|ui| {
                                    ui.set_max_width((hero_w - 250.0).max(260.0));
                                    ui.label(text_bold(&show.name, 30.0));
                                    ui.add_space(6.0);

                                    // Metadata pills row
                                    ui.horizontal_wrapped(|ui| {
                                        let status_str = if show.status.is_empty() {
                                            "Tracked"
                                        } else {
                                            show.status.as_str()
                                        };
                                        let st_kind = match status_str.to_ascii_lowercase().as_str()
                                        {
                                            "running" => "online",
                                            "ended" => "ignored",
                                            _ => "info",
                                        };
                                        badge(ui, status_str, st_kind);
                                        if paused {
                                            badge(ui, "Auto-hunt paused", "gold");
                                        }
                                        if let Some(ref d) = show.first_air_date {
                                            let yr = d.get(0..4).unwrap_or(d);
                                            ui.label(text_dim(format!("Since {}", yr), 13.0));
                                        }
                                        ui.label(text_muted("·", 13.0));
                                        ui.label(text_dim(
                                            format!(
                                                "{} / {} episodes ({}%)",
                                                downloaded, total_raw, pct_int
                                            ),
                                            13.0,
                                        ));
                                    });

                                    ui.add_space(8.0);
                                    slim_progress(ui, pct, 280.0);
                                    ui.add_space(12.0);

                                    if !show.overview.trim().is_empty() {
                                        ui.allocate_ui(
                                            Vec2::new(ui.available_width().min(660.0), 0.0),
                                            |ui| {
                                                ui.label(
                                                    RichText::new(&show.overview)
                                                        .size(13.5)
                                                        .color(Color32::from_rgb(194, 191, 184)),
                                                );
                                            },
                                        );
                                    }

                                    ui.add_space(14.0);
                                    divider(ui);
                                    ui.add_space(10.0);

                                    // Clean inline show preferences bar
                                    ui.horizontal_wrapped(|ui| {
                                        let mut mon = !paused;
                                        if ui
                                            .checkbox(&mut mon, "Monitor for new episodes")
                                            .changed()
                                        {
                                            toggle_monitor = true;
                                        }
                                        ui.add_space(16.0);
                                        ui.label(text_muted("Preferred resolution", 12.0));
                                        let current =
                                            show.preferred_resolution.clone().unwrap_or_default();
                                        let mut chosen = current.clone();
                                        egui::ComboBox::from_id_salt("show_res")
                                            .width(126.0)
                                            .selected_text(if chosen.is_empty() {
                                                "Use global"
                                            } else {
                                                &chosen
                                            })
                                            .show_ui(ui, |ui| {
                                                ui.selectable_value(
                                                    &mut chosen,
                                                    String::new(),
                                                    "Use global",
                                                );
                                                ui.selectable_value(
                                                    &mut chosen,
                                                    "720p".into(),
                                                    "720p",
                                                );
                                                ui.selectable_value(
                                                    &mut chosen,
                                                    "1080p".into(),
                                                    "1080p",
                                                );
                                                ui.selectable_value(
                                                    &mut chosen,
                                                    "2160p".into(),
                                                    "2160p",
                                                );
                                            });
                                        if chosen != current {
                                            new_res = Some(chosen);
                                        }
                                        ui.add_space(12.0);
                                        ui.label(text_muted("Minimum", 12.0));
                                        let cur_min =
                                            show.minimum_resolution.clone().unwrap_or_default();
                                        let mut chosen_min = cur_min.clone();
                                        egui::ComboBox::from_id_salt("show_min_res")
                                            .width(114.0)
                                            .selected_text(if chosen_min.is_empty() {
                                                "Use global"
                                            } else {
                                                &chosen_min
                                            })
                                            .show_ui(ui, |ui| {
                                                ui.selectable_value(
                                                    &mut chosen_min,
                                                    String::new(),
                                                    "Use global",
                                                );
                                                ui.selectable_value(
                                                    &mut chosen_min,
                                                    "720p".into(),
                                                    "720p",
                                                );
                                                ui.selectable_value(
                                                    &mut chosen_min,
                                                    "1080p".into(),
                                                    "1080p",
                                                );
                                                ui.selectable_value(
                                                    &mut chosen_min,
                                                    "2160p".into(),
                                                    "2160p",
                                                );
                                            });
                                        if chosen_min != cur_min {
                                            new_min_res = Some(chosen_min);
                                        }
                                    });

                                    ui.add_space(8.0);
                                    // Per-show min file size (MB) + Library folder override
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(text_muted("Min size (MB, 0=global):", 11.5));
                                        let mut s720 = show.min_size_mb_720p.unwrap_or(0);
                                        let mut s1080 = show.min_size_mb_1080p.unwrap_or(0);
                                        let mut s2160 = show.min_size_mb_2160p.unwrap_or(0);
                                        let mut sz_changed = false;
                                        ui.label(text_dim("720p", 11.5));
                                        if num_edit_u64(ui, "sh_min720", &mut s720, 0, 50_000, 62.0) {
                                            sz_changed = true;
                                        }
                                        ui.label(text_dim("1080p", 11.5));
                                        if num_edit_u64(ui, "sh_min1080", &mut s1080, 0, 50_000, 62.0) {
                                            sz_changed = true;
                                        }
                                        ui.label(text_dim("2160p", 11.5));
                                        if num_edit_u64(ui, "sh_min2160", &mut s2160, 0, 50_000, 62.0) {
                                            sz_changed = true;
                                        }
                                        if sz_changed {
                                            new_min_sizes = Some((
                                                (s720 > 0).then_some(s720),
                                                (s1080 > 0).then_some(s1080),
                                                (s2160 > 0).then_some(s2160),
                                            ));
                                        }
                                    });
                                    ui.add_space(6.0);
                                    ui.horizontal(|ui| {
                                        ui.label(text_muted("Folder override", 11.5));
                                        let mut lp_buf =
                                            show.library_path.clone().unwrap_or_default();
                                        let r = ui.add(input_singleline(
                                            &mut lp_buf,
                                            "Auto (from TV Library Roots)",
                                            280.0,
                                        ));
                                        if r.lost_focus() && lp_buf != show.library_path.clone().unwrap_or_default() {
                                            let trimmed = lp_buf.trim().to_string();
                                            new_lib_path = Some((!trimmed.is_empty()).then_some(trimmed));
                                        }
                                        if small_soft_btn(ui, "Browse…").clicked() {
                                            if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                                                new_lib_path = Some(Some(dir.to_string_lossy().to_string()));
                                            }
                                        }
                                        if show.library_path.is_some() && small_ghost_btn(ui, "Clear").clicked() {
                                            new_lib_path = Some(None);
                                        }
                                    });
                                });
                            });
                        })
                        .response;
                    ui.painter().set(
                        backdrop_slot,
                        hero_backdrop_shape(inner_resp.rect, Rounding::same(12.0), hero_tex),
                    );
                });

            ui.add_space(18.0);

            // Season pills bar + Set all in season dropdown (dedicated right lane so wrapped pills never overlap)
            let bar_w = ui.available_width();
            let dropdown_lane = if self.selected_season.is_some() {
                176.0_f32
            } else {
                0.0_f32
            };
            let pills_w = (bar_w - dropdown_lane - 12.0).max(200.0);
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(
                    Vec2::new(pills_w, 0.0),
                    Layout::left_to_right(Align::Center).with_main_wrap(true),
                    |ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                        for s in &show.seasons {
                            let active = self.selected_season == Some(s.season_number);
                            let s_dl = s
                                .episodes
                                .iter()
                                .filter(|e| e.status == "downloaded")
                                .count();
                            let label = format!(
                                "Season {}  ({}/{})",
                                s.season_number,
                                s_dl,
                                s.episodes.len()
                            );
                            if filter_pill(ui, active, &label).clicked() {
                                self.selected_season = Some(s.season_number);
                            }
                        }
                    },
                );
                if let Some(sn) = self.selected_season {
                    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                        let mut bulk_pick = String::new();
                        egui::ComboBox::from_id_salt(format!("season_bulk_{}", sn))
                            .width(160.0)
                            .selected_text("Set all in season…")
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut bulk_pick, "missing".into(), "Mark all Missing");
                                ui.selectable_value(&mut bulk_pick, "downloaded".into(), "Mark all Downloaded");
                                ui.selectable_value(&mut bulk_pick, "ignored".into(), "Mark all Ignored");
                                ui.selectable_value(&mut bulk_pick, "upcoming".into(), "Mark all Upcoming");
                            });
                        if !bulk_pick.is_empty() {
                            season_bulk_override = Some((sn, bulk_pick));
                        }
                    });
                }
            });

            ui.add_space(10.0);

            // Pixel-Exact Aligned Episode Table (.table-wrap)
            if let Some(sn) = self.selected_season {
                if let Some(season) = show.seasons.iter().find(|s| s.season_number == sn) {
                    let table_w = ui.available_width();
                    let pad_x = 18.0_f32;
                    let col_gap = 12.0_f32;
                    let w_ep = 74.0_f32;
                    let w_date = 98.0_f32;
                    let w_status = 124.0_f32;
                    let w_act = 178.0_f32;
                    let w_title = (table_w - pad_x * 2.0 - w_ep - w_date - w_status - w_act - col_gap * 4.0)
                        .max(140.0);

                    let x_ep = pad_x;
                    let x_title = x_ep + w_ep + col_gap;
                    let x_date = x_title + w_title + col_gap;
                    let x_status = x_date + w_date + col_gap;
                    let x_act = x_status + w_status + col_gap;

                    Frame::none()
                        .fill(BG_CARD)
                        .rounding(Rounding::same(10.0))
                        .stroke(Stroke::new(1.0_f32, BORDER))
                        .inner_margin(0.0)
                        .show(ui, |ui| {
                            ui.set_width(table_w);
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 0.0;

                                // Table column header (exact pixel X-alignment with rows)
                                let (hdr_rect, _) = ui.allocate_exact_size(
                                    Vec2::new(table_w, 36.0),
                                    egui::Sense::hover(),
                                );
                                ui.painter().rect_filled(
                                    hdr_rect,
                                    Rounding {
                                        nw: 10.0,
                                        ne: 10.0,
                                        sw: 0.0,
                                        se: 0.0,
                                    },
                                    BG_TABLE_HEAD,
                                );
                                let col_rect = |base: egui::Rect, dx: f32, w: f32| {
                                    egui::Rect::from_min_size(
                                        egui::pos2(base.left() + dx, base.top()),
                                        Vec2::new(w, base.height()),
                                    )
                                };
                                for (dx, w, lbl, right_align) in [
                                    (x_ep, w_ep, "EP", false),
                                    (x_title, w_title, "TITLE", false),
                                    (x_date, w_date, "AIR DATE", false),
                                    (x_status, w_status, "STATUS", false),
                                    (x_act, w_act, "ACTIONS", true),
                                ] {
                                    let r = col_rect(hdr_rect, dx, w);
                                    ui.allocate_new_ui(egui::UiBuilder::new().max_rect(r), |ui| {
                                        if right_align {
                                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                field_label(ui, lbl);
                                            });
                                        } else {
                                            ui.horizontal_centered(|ui| {
                                                field_label(ui, lbl);
                                            });
                                        }
                                    });
                                }

                                for (row_idx, ep) in season.episodes.iter().enumerate() {
                                    divider(ui);
                                    let is_dl = self.engine.has_episode_activity(
                                        show.tmdb_id,
                                        ep.season_number,
                                        ep.episode_number,
                                    );
                                    let eff_status = if is_dl {
                                        "downloading"
                                    } else if ep.status.is_empty() {
                                        "upcoming"
                                    } else {
                                        ep.status.as_str()
                                    };

                                    let row_h = if ep.local_path.is_some() { 54.0 } else { 44.0 };
                                    let (row_rect, row_resp) = ui.allocate_exact_size(
                                        Vec2::new(table_w, row_h),
                                        egui::Sense::hover(),
                                    );
                                    let is_last = row_idx + 1 == season.episodes.len();
                                    let row_round = if is_last {
                                        Rounding {
                                            nw: 0.0,
                                            ne: 0.0,
                                            sw: 10.0,
                                            se: 10.0,
                                        }
                                    } else {
                                        Rounding::ZERO
                                    };
                                    if row_resp.hovered() {
                                        ui.painter().rect_filled(row_rect, row_round, BG_ROW_HOVER);
                                    } else if row_idx % 2 == 1 {
                                        ui.painter().rect_filled(
                                            row_rect,
                                            row_round,
                                            Color32::from_rgb(26, 27, 33),
                                        );
                                    }

                                    // 1. EP code
                                    ui.allocate_new_ui(
                                        egui::UiBuilder::new().max_rect(col_rect(row_rect, x_ep, w_ep)),
                                        |ui| {
                                            ui.horizontal_centered(|ui| {
                                                ui.label(text_mono(
                                                    format!(
                                                        "S{:02}E{:02}",
                                                        ep.season_number, ep.episode_number
                                                    ),
                                                    12.0,
                                                    TEXT_SECONDARY,
                                                ));
                                            });
                                        },
                                    );

                                    // 2. Title (+ subtle local file path when downloaded, vertically centered!)
                                    let title_r = col_rect(row_rect, x_title, w_title);
                                    ui.allocate_new_ui(egui::UiBuilder::new().max_rect(title_r), |ui| {
                                        let name = if ep.name.trim().is_empty() {
                                            "TBA"
                                        } else {
                                            ep.name.as_str()
                                        };
                                        if let Some(ref lp) = ep.local_path {
                                            ui.vertical(|ui| {
                                                ui.add_space(7.0);
                                                ui.spacing_mut().item_spacing.y = 2.0;
                                                ui.add(
                                                    egui::Label::new(text_semibold(name, 13.5))
                                                        .truncate(),
                                                );
                                                let file_only = std::path::Path::new(lp)
                                                    .file_name()
                                                    .and_then(|n| n.to_str())
                                                    .unwrap_or(lp);
                                                ui.add(
                                                    egui::Label::new(text_mono(
                                                        file_only,
                                                        10.5,
                                                        TEXT_MUTED,
                                                    ))
                                                    .truncate(),
                                                );
                                            });
                                        } else {
                                            ui.horizontal_centered(|ui| {
                                                ui.add(
                                                    egui::Label::new(text_semibold(name, 13.5))
                                                        .truncate(),
                                                );
                                            });
                                        }
                                    });

                                    // 3. Aligned Air Date
                                    ui.allocate_new_ui(
                                        egui::UiBuilder::new()
                                            .max_rect(col_rect(row_rect, x_date, w_date)),
                                        |ui| {
                                            ui.horizontal_centered(|ui| {
                                                ui.label(text_mono(
                                                    ep.air_date.as_deref().unwrap_or("—"),
                                                    12.0,
                                                    TEXT_MUTED,
                                                ));
                                            });
                                        },
                                    );

                                    // 4. Colored Status Pill / Inline Status Dropdown
                                    ui.allocate_new_ui(
                                        egui::UiBuilder::new()
                                            .max_rect(col_rect(row_rect, x_status, w_status)),
                                        |ui| {
                                            ui.horizontal_centered(|ui| {
                                                if is_dl {
                                                    badge(ui, "downloading", "downloading");
                                                } else {
                                                    let (fg, bg, bdr) = badge_colors(eff_status);
                                                    let mut picked = eff_status.to_string();
                                                    let orig_widgets = ui.visuals().widgets.clone();
                                                    ui.scope(|ui| {
                                                        ui.spacing_mut().button_padding =
                                                            Vec2::new(8.0, 3.0);
                                                        ui.spacing_mut().interact_size.y = 22.0;
                                                        let v = ui.visuals_mut();
                                                        v.widgets.inactive.bg_fill = bg;
                                                        v.widgets.inactive.weak_bg_fill = bg;
                                                        v.widgets.inactive.bg_stroke =
                                                            Stroke::new(1.0_f32, bdr);
                                                        v.widgets.inactive.fg_stroke =
                                                            Stroke::new(1.0_f32, fg);
                                                        v.widgets.inactive.rounding =
                                                            Rounding::same(99.0);
                                                        v.widgets.hovered.bg_fill = bg;
                                                        v.widgets.hovered.weak_bg_fill = bg;
                                                        v.widgets.hovered.bg_stroke =
                                                            Stroke::new(1.0_f32, fg);
                                                        v.widgets.hovered.fg_stroke =
                                                            Stroke::new(1.0_f32, fg);
                                                        v.widgets.hovered.rounding =
                                                            Rounding::same(99.0);
                                                        egui::ComboBox::from_id_salt(format!(
                                                            "ep_st_{}_{}_{}",
                                                            show.tmdb_id,
                                                            ep.season_number,
                                                            ep.episode_number
                                                        ))
                                                        .width(114.0)
                                                        .selected_text(
                                                            RichText::new(
                                                                eff_status.to_ascii_uppercase(),
                                                            )
                                                            .family(font_semibold())
                                                            .size(9.5)
                                                            .color(fg),
                                                        )
                                                        .show_ui(ui, |ui| {
                                                            // Restore clean obsidian menu visuals inside dropdown
                                                            ui.visuals_mut().widgets =
                                                                orig_widgets.clone();
                                                            for st_opt in [
                                                                "missing",
                                                                "downloaded",
                                                                "ignored",
                                                                "upcoming",
                                                            ] {
                                                                let (c, _, _) =
                                                                    badge_colors(st_opt);
                                                                let lbl = RichText::new(format!(
                                                                    "●  {}",
                                                                    st_opt
                                                                ))
                                                                .size(12.5)
                                                                .color(c);
                                                                ui.selectable_value(
                                                                    &mut picked,
                                                                    st_opt.into(),
                                                                    lbl,
                                                                );
                                                            }
                                                        });
                                                    });
                                                    if picked != eff_status {
                                                        ep_override = Some((
                                                            ep.season_number,
                                                            ep.episode_number,
                                                            picked,
                                                        ));
                                                    }
                                                }
                                            });
                                        },
                                    );

                                    // 5. Sleek Contextual Row Actions (compact 26px buttons!)
                                    ui.allocate_new_ui(
                                        egui::UiBuilder::new()
                                            .max_rect(col_rect(row_rect, x_act, w_act)),
                                        |ui| {
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    ui.spacing_mut().item_spacing.x = 6.0;
                                                    if eff_status == "downloaded" {
                                                        if small_soft_btn(ui, "Get other").clicked()
                                                        {
                                                            search_ep = Some((
                                                                ep.season_number,
                                                                ep.episode_number,
                                                                ep.name.clone(),
                                                                false,
                                                            ));
                                                        }
                                                    } else if matches!(
                                                        eff_status,
                                                        "missing" | "aired"
                                                    ) {
                                                        if small_soft_btn(ui, "Search").clicked() {
                                                            search_ep = Some((
                                                                ep.season_number,
                                                                ep.episode_number,
                                                                ep.name.clone(),
                                                                false,
                                                            ));
                                                        }
                                                        if small_primary_btn(ui, "Get best")
                                                            .clicked()
                                                        {
                                                            search_ep = Some((
                                                                ep.season_number,
                                                                ep.episode_number,
                                                                ep.name.clone(),
                                                                true,
                                                            ));
                                                        }
                                                    } else if small_ghost_btn(ui, "Search")
                                                        .clicked()
                                                    {
                                                        search_ep = Some((
                                                            ep.season_number,
                                                            ep.episode_number,
                                                            ep.name.clone(),
                                                            false,
                                                        ));
                                                    }
                                                },
                                            );
                                        },
                                    );
                                }
                            });
                        });
                }
            }
            ui.add_space(20.0);
        });

        if let Some((sn, en, title, auto_best)) = search_ep {
            let ctx = ui.ctx().clone();
            self.open_episode_torrent_search(&ctx, show.clone(), sn, en, title, auto_best);
        }
        if refresh_clicked {
            let ctx = ui.ctx().clone();
            self.fetch_show(&ctx, show_id, true);
        }
        if trailer_clicked {
            let ctx = ui.ctx().clone();
            self.open_trailer_for_imdb(&ctx, show.imdb_id.clone(), show.name.clone());
        }
        if toggle_monitor {
            if let Some(s) = self.data.shows.iter_mut().find(|x| x.tmdb_id == show_id) {
                s.monitored = Some(s.monitored == Some(false));
            }
            self.persist();
        }
        if let Some(res) = new_res {
            if let Some(s) = self.data.shows.iter_mut().find(|x| x.tmdb_id == show_id) {
                s.preferred_resolution = if res.is_empty() { None } else { Some(res) };
            }
            self.persist();
        }
        if let Some(mres) = new_min_res {
            if let Some(s) = self.data.shows.iter_mut().find(|x| x.tmdb_id == show_id) {
                s.minimum_resolution = if mres.is_empty() { None } else { Some(mres) };
            }
            self.persist();
        }
        if let Some((m720, m1080, m2160)) = new_min_sizes {
            if let Some(s) = self.data.shows.iter_mut().find(|x| x.tmdb_id == show_id) {
                s.min_size_mb_720p = m720;
                s.min_size_mb_1080p = m1080;
                s.min_size_mb_2160p = m2160;
            }
            self.persist();
        }
        if let Some(lp) = new_lib_path {
            if let Some(s) = self.data.shows.iter_mut().find(|x| x.tmdb_id == show_id) {
                s.library_path = lp;
                refresh_show_local_statuses(s, &self.data.settings, &self.data.episode_overrides);
            }
            self.persist();
        }
        if let Some((sn, en, status)) = ep_override {
            self.data
                .episode_overrides
                .insert(episode_key(show_id, sn, en), status);
            if let Some(s) = self.data.shows.iter_mut().find(|x| x.tmdb_id == show_id) {
                refresh_show_local_statuses(s, &self.data.settings, &self.data.episode_overrides);
            }
            self.persist();
        }
        if let Some((sn, status)) = season_bulk_override {
            if let Some(s) = self.data.shows.iter().find(|x| x.tmdb_id == show_id).cloned() {
                if let Some(season) = s.seasons.iter().find(|se| se.season_number == sn) {
                    for ep in &season.episodes {
                        self.data.episode_overrides.insert(
                            episode_key(show_id, ep.season_number, ep.episode_number),
                            status.clone(),
                        );
                    }
                }
            }
            if let Some(s) = self.data.shows.iter_mut().find(|x| x.tmdb_id == show_id) {
                refresh_show_local_statuses(s, &self.data.settings, &self.data.episode_overrides);
            }
            self.persist();
            self.set_toast(format!("Updated all Season {} episodes to {}", sn, status), false);
        }
        if remove_clicked {
            self.data.shows.retain(|s| s.tmdb_id != show_id);
            self.selected_show_id = None;
            self.persist();
            self.set_toast("Show removed from Nightfeed (files on disk kept)", false);
        }
    }

    fn render_movies(&mut self, ui: &mut Ui) {
        if let Some(movie_id) = self.selected_movie_id {
            self.render_movie_detail(ui, movie_id);
            return;
        }

        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(text_bold("Movies", 26.0));
                ui.label(text_dim(format!("{} movies tracked", self.data.movies.len()), 13.0));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(
                        !self.hunting,
                        egui::Button::new(
                            RichText::new(if self.hunting { "Hunting…" } else { "Auto-hunt" })
                                .family(font_semibold())
                                .size(13.0)
                                .color(GOLD_INK),
                        )
                        .fill(GOLD)
                        .stroke(Stroke::new(1.0_f32, GOLD))
                        .rounding(Rounding::same(7.0)),
                    )
                    .clicked()
                {
                    let ctx = ui.ctx().clone();
                    self.start_auto_hunt(&ctx);
                }
                if soft_btn(ui, "Scan folders…").clicked() {
                    self.open_folder_scan_modal(ScanScope::Movies);
                }
            });
        });
        ui.add_space(12.0);

        let mut mv_do_search = false;
        let mut mv_clear = false;
        let mut mv_open_id: Option<i64> = None;
        let mut mv_add: Option<MovieSearchResult> = None;

        card(ui, |ui| {
            let row_w = ui.available_width();
            ui.allocate_ui_with_layout(
                Vec2::new(row_w, 34.0),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.label(text_semibold("Add movie", 13.5));
                    ui.add_space(4.0);
                    let input_w = (ui.available_width() - 190.0).max(200.0);
                    let resp = ui.add(input_singleline(
                        &mut self.movie_search_input,
                        "Search IMDb movies…",
                        input_w,
                    ));
                    let enter =
                        resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if (primary_btn(
                        ui,
                        if self.movie_searching {
                            "Searching…"
                        } else {
                            "Search"
                        },
                    )
                    .clicked()
                        || enter)
                        && !self.movie_searching
                    {
                        mv_do_search = true;
                    }
                    if !self.movie_search_results.is_empty() && ghost_btn(ui, "Clear").clicked() {
                        mv_clear = true;
                    }
                },
            );

            if !self.movie_search_results.is_empty() {
                ui.add_space(10.0);
                let results = self.movie_search_results.clone();
                ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
                    for r in results {
                        let tracked = self.data.movies.iter().any(|m| m.tmdb_id == r.id);
                        ui.horizontal(|ui| {
                            self.draw_poster(
                                ui,
                                r.poster_url.as_deref(),
                                Vec2::new(40.0, 60.0),
                                false,
                            );
                            ui.add_space(6.0);
                            ui.vertical(|ui| {
                                ui.label(text_semibold(&r.title, 14.0));
                                let meta = format!(
                                    "{}{}",
                                    r.release_year
                                        .map(|y| y.to_string())
                                        .unwrap_or_else(|| "—".into()),
                                    if r.overview.is_empty() {
                                        String::new()
                                    } else {
                                        format!(" · {}", r.overview)
                                    }
                                );
                                ui.label(text_dim(meta, 12.0));
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if tracked {
                                    if soft_btn(ui, "Open").clicked() {
                                        mv_open_id = Some(r.id);
                                    }
                                } else if primary_btn(ui, "+ Add").clicked() {
                                    mv_add = Some(r.clone());
                                }
                            });
                        });
                        divider(ui);
                    }
                });
            }
        });

        if mv_do_search {
            let ctx = ui.ctx().clone();
            self.start_movie_search(&ctx);
        }
        if mv_clear {
            self.movie_search_results.clear();
        }
        if let Some(id) = mv_open_id {
            self.selected_movie_id = Some(id);
        }
        if let Some(r) = mv_add {
            let ctx = ui.ctx().clone();
            self.fetch_movie(
                &ctx,
                r.id,
                Some(r.title),
                r.poster_url,
                r.release_year,
                true,
            );
            self.movie_search_results.clear();
        }

        ui.add_space(12.0);

        ui.horizontal(|ui| {
            ui.add(input_singleline(
                &mut self.movie_query,
                "Filter movies…",
                260.0,
            ));
            ui.add_space(6.0);
            for (f, lbl) in [
                (MovieFilter::All, "All"),
                (MovieFilter::Missing, "Missing"),
                (MovieFilter::Downloaded, "Downloaded"),
            ] {
                if filter_pill(ui, self.movie_filter == f, lbl).clicked() {
                    self.movie_filter = f;
                }
            }
        });
        ui.add_space(14.0);

        let q = self.movie_query.trim().to_ascii_lowercase();
        let filtered: Vec<Movie> = self
            .data
            .movies
            .iter()
            .filter(|m| {
                if !q.is_empty() && !m.title.to_ascii_lowercase().contains(&q) {
                    return false;
                }
                match self.movie_filter {
                    MovieFilter::All => true,
                    MovieFilter::Missing => m.status != "downloaded",
                    MovieFilter::Downloaded => m.status == "downloaded",
                }
            })
            .cloned()
            .collect();

        // Bulk action bar when 1+ movies are checked
        if !self.selected_movies_bulk.is_empty() {
            let sel_cnt = self.selected_movies_bulk.len();
            let vis_ids: Vec<i64> = filtered.iter().map(|m| m.tmdb_id).collect();
            let mut bulk_act: Option<&'static str> = None;
            card(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(text_semibold(
                        format!("{} selected · {} visible", sel_cnt, vis_ids.len()),
                        13.0,
                    ));
                    ui.add_space(6.0);
                    if small_soft_btn(ui, "Select all visible").clicked() {
                        for id in &vis_ids {
                            self.selected_movies_bulk.insert(*id);
                        }
                    }
                    if small_ghost_btn(ui, "Clear").clicked() {
                        self.selected_movies_bulk.clear();
                    }
                    ui.add_space(8.0);
                    if small_soft_btn(ui, "Pause monitoring").clicked() {
                        bulk_act = Some("pause");
                    }
                    if small_soft_btn(ui, "Resume monitoring").clicked() {
                        bulk_act = Some("resume");
                    }
                    if small_soft_btn(ui, "Mark Missing").clicked() {
                        bulk_act = Some("missing");
                    }
                    if small_soft_btn(ui, "Mark Downloaded").clicked() {
                        bulk_act = Some("downloaded");
                    }
                    if danger_btn(ui, "Remove").clicked() {
                        bulk_act = Some("remove");
                    }
                });
            });
            ui.add_space(10.0);
            if let Some(act) = bulk_act {
                let ids = self.selected_movies_bulk.clone();
                match act {
                    "pause" => {
                        for m in &mut self.data.movies {
                            if ids.contains(&m.tmdb_id) {
                                m.monitored = Some(false);
                            }
                        }
                        self.persist();
                        self.set_toast(format!("Paused monitoring on {} movie(s)", ids.len()), false);
                    }
                    "resume" => {
                        for m in &mut self.data.movies {
                            if ids.contains(&m.tmdb_id) {
                                m.monitored = Some(true);
                            }
                        }
                        self.persist();
                        self.set_toast(format!("Resumed monitoring on {} movie(s)", ids.len()), false);
                    }
                    "missing" => {
                        for m in &mut self.data.movies {
                            if ids.contains(&m.tmdb_id) {
                                m.status = "missing".into();
                            }
                        }
                        self.persist();
                        self.set_toast(format!("Marked {} movie(s) as Missing", ids.len()), false);
                    }
                    "downloaded" => {
                        for m in &mut self.data.movies {
                            if ids.contains(&m.tmdb_id) {
                                m.status = "downloaded".into();
                            }
                        }
                        self.persist();
                        self.set_toast(format!("Marked {} movie(s) as Downloaded", ids.len()), false);
                    }
                    "remove" => {
                        self.data.movies.retain(|m| !ids.contains(&m.tmdb_id));
                        self.selected_movies_bulk.clear();
                        self.persist();
                        self.set_toast(
                            format!("Removed {} movie(s) from Nightfeed (files kept)", ids.len()),
                            false,
                        );
                    }
                    _ => {}
                }
            }
        }

        if filtered.is_empty() {
            card(ui, |ui| {
                ui.label(text_dim("No matching movies in your library.", 13.5));
            });
            return;
        }

        let gap = 16.0_f32;
        let avail = (ui.available_width() - 14.0).max(160.0);
        let cols = ((avail + gap) / (168.0 + gap)).floor().max(2.0) as usize;
        let card_w = ((avail - gap * (cols.saturating_sub(1)) as f32) / cols as f32)
            .clamp(148.0, 210.0)
            .floor();
        let poster_h = (card_w * 1.48).round();

        ScrollArea::vertical().show(ui, |ui| {
            for row in filtered.chunks(cols) {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    for movie in row {
                        let is_dl = self.engine.has_movie_activity(movie.tmdb_id);
                        let status = if is_dl {
                            "downloading"
                        } else if movie.status.is_empty() {
                            "missing"
                        } else {
                            movie.status.as_str()
                        };
                        let is_selected = self.selected_movies_bulk.contains(&movie.tmdb_id);
                        let card_border = if is_selected { GOLD } else { BORDER };
                        let frame_resp = Frame::none()
                            .fill(BG_CARD)
                            .rounding(Rounding::same(10.0))
                            .stroke(Stroke::new(if is_selected { 1.5_f32 } else { 1.0_f32 }, card_border))
                            .shadow(Shadow {
                                offset: Vec2::new(0.0, 6.0),
                                blur: 16.0,
                                spread: 0.0,
                                color: Color32::from_black_alpha(85),
                            })
                            .inner_margin(0.0)
                            .show(ui, |ui| {
                                ui.set_width(card_w);
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 0.0;
                                    let p_resp = self.draw_poster_rounded(
                                        ui,
                                        movie.poster_path.as_deref(),
                                        Vec2::new(card_w, poster_h),
                                        false,
                                        Rounding {
                                            nw: 10.0,
                                            ne: 10.0,
                                            sw: 0.0,
                                            se: 0.0,
                                        },
                                    );
                                    let p_rect = p_resp.rect;
                                    let cb_rect = egui::Rect::from_min_size(
                                        egui::pos2(p_rect.left() + 8.0, p_rect.top() + 8.0),
                                        Vec2::new(20.0, 20.0),
                                    );
                                    let cb_resp = ui.interact(
                                        cb_rect,
                                        ui.make_persistent_id(("mv_sel_cb", movie.tmdb_id)),
                                        egui::Sense::click(),
                                    );
                                    if is_selected || cb_resp.hovered() || p_resp.hovered() || !self.selected_movies_bulk.is_empty() {
                                        let cb_bg = if is_selected {
                                            GOLD
                                        } else {
                                            Color32::from_rgba_unmultiplied(18, 19, 24, 210)
                                        };
                                        ui.painter().rect(
                                            cb_rect,
                                            Rounding::same(5.0),
                                            cb_bg,
                                            Stroke::new(1.0_f32, if is_selected { GOLD } else { BORDER_STRONG }),
                                        );
                                        if is_selected {
                                            ui.painter().text(
                                                cb_rect.center(),
                                                egui::Align2::CENTER_CENTER,
                                                "✓",
                                                egui::FontId::new(12.0, font_bold()),
                                                GOLD_INK,
                                            );
                                        }
                                    }
                                    let cb_clicked = cb_resp.clicked();
                                    let vig_rect = egui::Rect::from_min_max(
                                        egui::pos2(p_rect.left(), p_rect.bottom() - 40.0),
                                        p_rect.right_bottom(),
                                    );
                                    paint_vertical_gradient(
                                        ui.painter(),
                                        vig_rect,
                                        Color32::from_rgba_unmultiplied(22, 23, 28, 0),
                                        Color32::from_rgba_unmultiplied(22, 23, 28, 225),
                                    );
                                    Frame::none()
                                        .inner_margin(egui::Margin::symmetric(11.0, 10.0))
                                        .show(ui, |ui| {
                                            ui.set_width(card_w - 22.0);
                                            ui.vertical(|ui| {
                                                ui.spacing_mut().item_spacing.y = 4.0;
                                                ui.add(
                                                    egui::Label::new(text_semibold(&movie.title, 13.5))
                                                        .truncate(),
                                                );
                                                let dot_col = match status {
                                                    "downloaded" => OK_GREEN,
                                                    "downloading" => GOLD,
                                                    _ => WARN_RED,
                                                };
                                                let meta = match movie.release_year {
                                                    Some(yr) => format!("{} · {}", yr, status),
                                                    None => status.to_string(),
                                                };
                                                ui.horizontal(|ui| {
                                                    ui.spacing_mut().item_spacing.x = 5.0;
                                                    ui.label(RichText::new("●").size(8.5).color(dot_col));
                                                    ui.label(
                                                        RichText::new(meta)
                                                            .size(11.5)
                                                            .color(TEXT_SECONDARY),
                                                    );
                                                });
                                            });
                                        });
                                    (p_resp, cb_clicked)
                                })
                                .inner
                            });
                        let card_rect = frame_resp.response.rect;
                        let (p_resp, cb_clicked) = frame_resp.inner;
                        let clicked = p_resp.clicked()
                            || frame_resp.response.interact(egui::Sense::click()).clicked();
                        let hovered = p_resp.hovered() || frame_resp.response.hovered();
                        if hovered {
                            ui.painter().rect_stroke(
                                card_rect,
                                Rounding::same(10.0),
                                Stroke::new(1.5_f32, GOLD),
                            );
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        if cb_clicked || (clicked && !self.selected_movies_bulk.is_empty()) {
                            if !self.selected_movies_bulk.remove(&movie.tmdb_id) {
                                self.selected_movies_bulk.insert(movie.tmdb_id);
                            }
                        } else if clicked {
                            self.selected_movie_id = Some(movie.tmdb_id);
                        }
                    }
                });
                ui.add_space(16.0);
            }
        });
    }

    fn render_movie_detail(&mut self, ui: &mut Ui, movie_id: i64) {
        let Some(movie) = self.data.movies.iter().find(|m| m.tmdb_id == movie_id).cloned() else {
            self.selected_movie_id = None;
            return;
        };
        let mut remove_clicked = false;
        let mut refresh_clicked = false;
        let mut trailer_clicked = false;
        let mut search_clicked = false;
        let mut best_clicked = false;
        let mut toggle_monitor = false;
        let mut new_res: Option<String> = None;

        ui.horizontal(|ui| {
            if ghost_btn(ui, "← Back to Movies").clicked() {
                self.selected_movie_id = None;
                self.torrent_search_ctx = None;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if danger_btn(ui, "Remove").clicked() {
                    remove_clicked = true;
                }
                if soft_btn(ui, "Refresh metadata").clicked() {
                    refresh_clicked = true;
                }
                if soft_btn(ui, "Trailer").clicked() {
                    trailer_clicked = true;
                }
            });
        });
        ui.add_space(12.0);

        let is_dl = self.engine.has_movie_activity(movie.tmdb_id);
        let eff_status = if is_dl {
            "downloading"
        } else if movie.status.is_empty() {
            "missing"
        } else {
            movie.status.as_str()
        };
        let paused = movie.monitored == Some(false);
        let hero_tex = movie
            .poster_path
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .and_then(|u| self.posters.get_or_request(ui.ctx(), u, true))
            .map(|t| (t.id(), t.size_vec2()));

        ScrollArea::vertical().show(ui, |ui| {
            let hero_w = ui.available_width();
            Frame::none()
                .fill(BG_CARD)
                .rounding(Rounding::same(12.0))
                .stroke(Stroke::new(1.0_f32, BORDER))
                .shadow(Shadow {
                    offset: Vec2::new(0.0, 10.0),
                    blur: 28.0,
                    spread: 0.0,
                    color: Color32::from_black_alpha(110),
                })
                .inner_margin(0.0)
                .show(ui, |ui| {
                    ui.set_width(hero_w);
                    let backdrop_slot = ui.painter().add(egui::Shape::Noop);
                    let inner_resp = Frame::none()
                        .inner_margin(egui::Margin::symmetric(24.0, 22.0))
                        .show(ui, |ui| {
                            ui.set_width((hero_w - 48.0).max(200.0));
                            ui.horizontal_top(|ui| {
                                let (p_wrap, _) = ui.allocate_exact_size(
                                    Vec2::new(186.0, 279.0),
                                    egui::Sense::hover(),
                                );
                                ui.painter().rect_filled(
                                    p_wrap.translate(Vec2::new(0.0, 8.0)),
                                    Rounding::same(10.0),
                                    Color32::from_black_alpha(135),
                                );
                                ui.allocate_new_ui(egui::UiBuilder::new().max_rect(p_wrap), |ui| {
                                    self.draw_poster_rounded(
                                        ui,
                                        movie.poster_path.as_deref(),
                                        Vec2::new(186.0, 279.0),
                                        true,
                                        Rounding::same(9.0),
                                    );
                                });
                                ui.painter().rect_stroke(
                                    p_wrap,
                                    Rounding::same(9.0),
                                    Stroke::new(1.0_f32, Color32::from_white_alpha(26)),
                                );

                                ui.add_space(24.0);
                                ui.vertical(|ui| {
                                    ui.set_max_width((hero_w - 266.0).max(260.0));
                                    ui.label(text_bold(&movie.title, 30.0));
                                    ui.add_space(6.0);
                                    ui.horizontal_wrapped(|ui| {
                                        badge(ui, eff_status, eff_status);
                                        if paused {
                                            badge(ui, "Paused", "gold");
                                        }
                                        if let Some(yr) = movie.release_year {
                                            ui.label(text_dim(yr.to_string(), 13.5));
                                        }
                                        if let Some(rt) = movie.runtime {
                                            ui.label(text_muted("·", 13.5));
                                            ui.label(text_dim(format!("{} min", rt), 13.5));
                                        }
                                    });

                                    ui.add_space(12.0);
                                    if !movie.overview.trim().is_empty() {
                                        ui.allocate_ui(
                                            Vec2::new(ui.available_width().min(660.0), 0.0),
                                            |ui| {
                                                ui.label(
                                                    RichText::new(&movie.overview)
                                                        .size(13.5)
                                                        .color(Color32::from_rgb(194, 191, 184)),
                                                );
                                            },
                                        );
                                    }

                                    if let Some(ref lp) = movie.local_path {
                                        ui.add_space(10.0);
                                        Frame::none()
                                            .fill(BG_INPUT)
                                            .rounding(Rounding::same(6.0))
                                            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                                            .inner_margin(egui::Margin::symmetric(10.0, 6.0))
                                            .show(ui, |ui| {
                                                ui.label(text_mono(lp, 11.5, OK_GREEN));
                                            });
                                    }

                                    ui.add_space(16.0);
                                    ui.horizontal(|ui| {
                                        if primary_btn(
                                            ui,
                                            if eff_status == "downloaded" {
                                                "Download upgrade / best"
                                            } else {
                                                "Download best"
                                            },
                                        )
                                        .clicked()
                                        {
                                            best_clicked = true;
                                        }
                                        if soft_btn(ui, "Search torrents").clicked() {
                                            search_clicked = true;
                                        }
                                    });

                                    ui.add_space(14.0);
                                    divider(ui);
                                    ui.add_space(10.0);

                                    ui.horizontal_wrapped(|ui| {
                                        let mut mon = !paused;
                                        if ui.checkbox(&mut mon, "Monitor for download").changed() {
                                            toggle_monitor = true;
                                        }
                                        ui.add_space(16.0);
                                        ui.label(text_muted("Preferred resolution", 12.0));
                                        let current =
                                            movie.preferred_resolution.clone().unwrap_or_default();
                                        let mut chosen = current.clone();
                                        egui::ComboBox::from_id_salt("movie_res")
                                            .width(126.0)
                                            .selected_text(if chosen.is_empty() {
                                                "Use global"
                                            } else {
                                                &chosen
                                            })
                                            .show_ui(ui, |ui| {
                                                ui.selectable_value(
                                                    &mut chosen,
                                                    String::new(),
                                                    "Use global",
                                                );
                                                ui.selectable_value(
                                                    &mut chosen,
                                                    "720p".into(),
                                                    "720p",
                                                );
                                                ui.selectable_value(
                                                    &mut chosen,
                                                    "1080p".into(),
                                                    "1080p",
                                                );
                                                ui.selectable_value(
                                                    &mut chosen,
                                                    "2160p".into(),
                                                    "2160p",
                                                );
                                            });
                                        if chosen != current {
                                            new_res = Some(chosen);
                                        }
                                    });
                                });
                            });
                        })
                        .response;
                    ui.painter().set(
                        backdrop_slot,
                        hero_backdrop_shape(inner_resp.rect, Rounding::same(12.0), hero_tex),
                    );
                });
        });

        if best_clicked {
            let ctx = ui.ctx().clone();
            self.open_movie_torrent_search(&ctx, movie.clone(), true);
        }
        if trailer_clicked {
            let ctx = ui.ctx().clone();
            let imdb_str = movie
                .imdb_id
                .clone()
                .or_else(|| (movie.tmdb_id > 0).then(|| imdb::number_to_imdb_id(movie.tmdb_id)));
            self.open_trailer_for_imdb(&ctx, imdb_str, movie.title.clone());
        }
        if search_clicked {
            let ctx = ui.ctx().clone();
            self.open_movie_torrent_search(&ctx, movie.clone(), false);
        }
        if toggle_monitor {
            if let Some(m) = self.data.movies.iter_mut().find(|x| x.tmdb_id == movie_id) {
                m.monitored = Some(m.monitored == Some(false));
            }
            self.persist();
        }
        if refresh_clicked {
            let ctx = ui.ctx().clone();
            self.fetch_movie(
                &ctx,
                movie_id,
                Some(movie.title.clone()),
                movie.poster_path.clone(),
                movie.release_year,
                true,
            );
        }
        if let Some(res) = new_res {
            if let Some(m) = self.data.movies.iter_mut().find(|x| x.tmdb_id == movie_id) {
                m.preferred_resolution = if res.is_empty() { None } else { Some(res) };
            }
            self.persist();
        }
        if remove_clicked {
            self.data.movies.retain(|m| m.tmdb_id != movie_id);
            self.selected_movie_id = None;
            self.persist();
            self.set_toast("Movie removed from Nightfeed (files on disk kept)", false);
        }
    }

    fn render_downloads(&mut self, ui: &mut Ui) {
        let vpn_st = self.vpn.status();
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(text_bold("Downloads", 26.0));
                let queued_cnt = self
                    .live_downloads
                    .iter()
                    .filter(|d| d.status == "queued")
                    .count();
                let active_cnt = self.live_downloads.len().saturating_sub(queued_cnt);
                let subtitle = if queued_cnt > 0 {
                    format!("{} active · {} queued", active_cnt, queued_cnt)
                } else {
                    format!("{} active transfer(s)", self.live_downloads.len())
                };
                ui.label(text_dim(subtitle, 13.0));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(
                        !self.hunting,
                        egui::Button::new(
                            RichText::new(if self.hunting { "Hunting…" } else { "Run Auto-Hunt" })
                                .family(font_semibold())
                                .size(13.0)
                                .color(GOLD_INK),
                        )
                        .fill(GOLD)
                        .stroke(Stroke::new(1.0_f32, GOLD))
                        .rounding(Rounding::same(7.0)),
                    )
                    .clicked()
                {
                    let ctx = ui.ctx().clone();
                    self.start_auto_hunt(&ctx);
                }
                if soft_btn(
                    ui,
                    if self.manual_torrent_open {
                        "Close Add torrent"
                    } else {
                        "+ Add torrent"
                    },
                )
                .clicked()
                {
                    self.manual_torrent_open = !self.manual_torrent_open;
                    self.manual_torrent_error = None;
                }
            });
        });
        ui.add_space(12.0);

        if self.manual_torrent_open {
            card(ui, |ui| {
                ui.label(text_semibold("Add manual magnet or .torrent file", 14.0));
                ui.label(text_dim(
                    "Auto-detects TV show or Movie (including bare magnets via torrent metadata), or choose TV Show / Movie manually below.",
                    12.0,
                ));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.label(text_muted("Type:", 12.0));
                    if filter_pill(ui, self.manual_media_kind == ManualMediaKind::Auto, "Auto")
                        .clicked()
                    {
                        self.manual_media_kind = ManualMediaKind::Auto;
                    }
                    if filter_pill(
                        ui,
                        self.manual_media_kind == ManualMediaKind::TvShow,
                        "TV Show",
                    )
                    .clicked()
                    {
                        self.manual_media_kind = ManualMediaKind::TvShow;
                    }
                    if filter_pill(
                        ui,
                        self.manual_media_kind == ManualMediaKind::Movie,
                        "Movie",
                    )
                    .clicked()
                    {
                        self.manual_media_kind = ManualMediaKind::Movie;
                    }
                });
                if self.manual_media_kind == ManualMediaKind::TvShow {
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label(text_muted("Title:", 12.0));
                        ui.add(input_singleline(
                            &mut self.manual_title_override,
                            "Auto from torrent (or type show name)",
                            230.0,
                        ));
                        ui.add_space(6.0);
                        ui.label(text_muted("Season:", 12.0));
                        ui.add(input_singleline(
                            &mut self.manual_season_override,
                            "Auto",
                            54.0,
                        ));
                        ui.add_space(4.0);
                        ui.label(text_muted("Episode:", 12.0));
                        ui.add(input_singleline(
                            &mut self.manual_episode_override,
                            "Auto",
                            54.0,
                        ));
                    });
                } else if self.manual_media_kind == ManualMediaKind::Movie {
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label(text_muted("Title:", 12.0));
                        ui.add(input_singleline(
                            &mut self.manual_title_override,
                            "Auto from torrent (or type movie title)",
                            260.0,
                        ));
                        ui.add_space(6.0);
                        ui.label(text_muted("Year:", 12.0));
                        ui.add(input_singleline(
                            &mut self.manual_year_override,
                            "Auto",
                            68.0,
                        ));
                    });
                }
                ui.add_space(8.0);
                let mut add_magnet_clicked = false;
                let mut pick_torrent_clicked = false;
                ui.horizontal(|ui| {
                    let w = (ui.available_width() - 280.0).max(180.0);
                    let resp = ui.add(input_singleline(
                        &mut self.manual_magnet_input,
                        "magnet:?xt=urn:btih:…",
                        w,
                    ));
                    if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        add_magnet_clicked = true;
                    }
                    if ui
                        .add_enabled(
                            !self.manual_torrent_busy && !self.manual_magnet_input.trim().is_empty(),
                            egui::Button::new(
                                RichText::new(if self.manual_torrent_busy {
                                    "Resolving…"
                                } else {
                                    "Add magnet"
                                })
                                .family(font_semibold())
                                .size(12.5)
                                .color(GOLD_INK),
                            )
                            .fill(GOLD)
                            .rounding(Rounding::same(6.0)),
                        )
                        .clicked()
                    {
                        add_magnet_clicked = true;
                    }
                    if ui
                        .add_enabled(!self.manual_torrent_busy, egui::Button::new("Add .torrent file…"))
                        .clicked()
                    {
                        pick_torrent_clicked = true;
                    }
                });
                if let Some(ref err) = self.manual_torrent_error {
                    ui.add_space(6.0);
                    ui.label(RichText::new(err).size(12.0).color(WARN_RED));
                }
                if add_magnet_clicked {
                    let ctx = ui.ctx().clone();
                    let parsed = library_scan::parse_manual_magnet(&self.manual_magnet_input)
                        .map_err(|e| e.to_string());
                    self.start_manual_torrent_resolve(&ctx, parsed);
                }
                if pick_torrent_clicked {
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("Torrent file", &["torrent"])
                        .pick_file()
                    {
                        let ctx = ui.ctx().clone();
                        let parsed = library_scan::parse_manual_torrent_file(&path)
                            .map_err(|e| e.to_string());
                        self.start_manual_torrent_resolve(&ctx, parsed);
                    }
                }
            });
            ui.add_space(10.0);
        }

        if vpn_st.kill_switch {
            let w = ui.available_width();
            Frame::none()
                .fill(Color32::from_rgb(42, 18, 18))
                .rounding(Rounding::same(8.0))
                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(122, 48, 48)))
                .inner_margin(egui::Margin::symmetric(16.0, 12.0))
                .show(ui, |ui| {
                    ui.set_width((w - 32.0).max(100.0));
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(
                                "VPN kill switch is ON — torrents are paused until OpenVPN connects.",
                            )
                            .family(font_semibold())
                            .color(WARN_RED),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if primary_btn(ui, "Connect VPN").clicked() {
                                self.vpn.connect(self.data.settings.clone());
                            }
                        });
                    });
                });
            ui.add_space(10.0);
        }

        if self.live_downloads.is_empty() {
            card(ui, |ui| {
                ui.add_space(28.0);
                ui.vertical_centered(|ui| {
                    ui.label(text_semibold("No active downloads", 16.0));
                    ui.add_space(4.0);
                    ui.label(text_dim(
                        "Open any TV Show or Movie to Search or Download best, or click Run Auto-Hunt above.",
                        13.0,
                    ));
                });
                ui.add_space(28.0);
            });
            return;
        }

        let items = self.live_downloads.clone();
        ScrollArea::vertical().show(ui, |ui| {
            for d in items {
                card(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(text_semibold(&d.name, 14.5));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if danger_btn(ui, "Cancel").clicked() {
                                self.engine.cancel(&d.id);
                            }
                            if d.status == "paused" {
                                if soft_btn(ui, "Resume").clicked() {
                                    if self.ensure_vpn_allows_torrents() {
                                        self.engine.resume(&d.id);
                                    }
                                }
                            } else if d.status == "downloading" && soft_btn(ui, "Pause").clicked() {
                                self.engine.pause(&d.id);
                            }
                            badge(ui, &d.status, &d.status);
                        });
                    });
                    ui.add_space(8.0);
                    slim_progress(ui, d.progress as f32, ui.available_width());
                    ui.add_space(4.0);
                    if d.status == "queued" {
                        ui.label(text_mono(
                            "Waiting for an open download slot (max 3 active)…",
                            11.5,
                            TEXT_MUTED,
                        ));
                    } else {
                        let peer_str = if d.num_seeders > 0 {
                            format!("{} peer(s) ({} seed)", d.num_peers, d.num_seeders)
                        } else {
                            format!("{} peer(s)", d.num_peers)
                        };
                        ui.label(text_mono(
                            format!(
                                "{:.1}%  ·  Down {}  ·  Up {}  ·  {}",
                                d.progress * 100.0,
                                fmt_speed(d.download_speed),
                                fmt_speed(d.upload_speed),
                                peer_str
                            ),
                            11.5,
                            TEXT_SECONDARY,
                        ));
                    }
                    if let Some(ref err) = d.error {
                        ui.add_space(4.0);
                        ui.label(RichText::new(err).size(12.0).color(WARN_RED));
                    }
                });
                ui.add_space(8.0);
            }
        });
    }

    fn render_calendar(&mut self, ui: &mut Ui) {
        let today = Local::now().date_naive();
        let days_from_mon = today.weekday().num_days_from_monday() as i64;
        let week_start =
            today - Duration::days(days_from_mon) + Duration::weeks(self.calendar_week_offset);
        let week_end = week_start + Duration::days(6);

        // Pre-collect episodes by day index (0..7)
        let mut by_day: Vec<Vec<(i64, String, i32, i32, String, String)>> = vec![Vec::new(); 7];
        let mut total_eps = 0usize;
        for offset in 0..7 {
            let day_str = (week_start + Duration::days(offset as i64))
                .format("%Y-%m-%d")
                .to_string();
            for show in &self.data.shows {
                for season in &show.seasons {
                    for ep in &season.episodes {
                        if ep.air_date.as_deref() == Some(day_str.as_str()) {
                            total_eps += 1;
                            by_day[offset].push((
                                show.tmdb_id,
                                show.name.clone(),
                                ep.season_number,
                                ep.episode_number,
                                ep.name.clone(),
                                ep.status.clone(),
                            ));
                        }
                    }
                }
            }
        }

        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(text_bold("Calendar", 26.0));
                ui.label(text_dim(
                    format!(
                        "{} – {} · {} episode{}",
                        week_start.format("%b %d"),
                        week_end.format("%b %d, %Y"),
                        total_eps,
                        if total_eps == 1 { "" } else { "s" }
                    ),
                    13.0,
                ));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if soft_btn(ui, "Next →").clicked() {
                    self.calendar_week_offset += 1;
                }
                let is_this_week = self.calendar_week_offset == 0;
                if is_this_week {
                    ui.add(
                        egui::Button::new(
                            RichText::new("This week")
                                .family(font_semibold())
                                .size(13.0)
                                .color(GOLD),
                        )
                        .fill(GOLD_SOFT)
                        .stroke(Stroke::new(1.0_f32, GOLD_DIM))
                        .rounding(Rounding::same(7.0)),
                    );
                } else if soft_btn(ui, "This week").clicked() {
                    self.calendar_week_offset = 0;
                }
                if soft_btn(ui, "← Previous").clicked() {
                    self.calendar_week_offset -= 1;
                }
            });
        });
        ui.add_space(12.0);

        let mut open_show: Option<(i64, i32)> = None;
        let min_h = (ui.available_height() - 16.0).max(420.0);

        ScrollArea::vertical().show(ui, |ui| {
            ui.columns(7, |cols| {
                for offset in 0..7 {
                    let day = week_start + Duration::days(offset as i64);
                    let is_today = day == today;
                    let col_ui = &mut cols[offset];
                    let col_w = col_ui.available_width();
                    Frame::none()
                        .fill(if is_today { GOLD_SOFT } else { BG_CARD })
                        .rounding(Rounding::same(10.0))
                        .stroke(Stroke::new(
                            1.0_f32,
                            if is_today { GOLD_DIM } else { BORDER },
                        ))
                        .inner_margin(egui::Margin::symmetric(10.0, 12.0))
                        .show(col_ui, |ui| {
                            ui.set_width((col_w - 20.0).max(60.0));
                            ui.set_min_height(min_h);
                            ui.vertical(|ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(day.format("%a").to_string().to_ascii_uppercase())
                                            .family(font_bold())
                                            .size(11.0)
                                            .color(if is_today { GOLD } else { TEXT_MUTED }),
                                    );
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        ui.label(
                                            RichText::new(day.format("%d").to_string())
                                                .family(font_bold())
                                                .size(13.5)
                                                .color(if is_today { GOLD } else { TEXT_SECONDARY }),
                                        );
                                    });
                                });
                                ui.add_space(6.0);
                                divider(ui);
                                ui.add_space(8.0);

                                let eps = &by_day[offset];
                                if eps.is_empty() {
                                    if is_today {
                                        ui.label(text_muted("Nothing today", 11.5));
                                    }
                                } else {
                                    for (sid, sname, sn, en, ename, status) in eps {
                                        let card_w = ui.available_width();
                                        let ep_resp = Frame::none()
                                            .fill(BG_MAIN)
                                            .rounding(Rounding::same(7.0))
                                            .stroke(Stroke::new(1.0_f32, BORDER))
                                            .inner_margin(egui::Margin::symmetric(8.0, 8.0))
                                            .show(ui, |ui| {
                                                ui.set_width((card_w - 16.0).max(40.0));
                                                ui.vertical(|ui| {
                                                    ui.spacing_mut().item_spacing.y = 3.0;
                                                    ui.add(
                                                        egui::Label::new(text_semibold(sname, 12.0))
                                                            .truncate(),
                                                    );
                                                    let meta = if ename.is_empty() {
                                                        format!("S{:02}E{:02}", sn, en)
                                                    } else {
                                                        format!("S{:02}E{:02} · {}", sn, en, ename)
                                                    };
                                                    ui.add(
                                                        egui::Label::new(text_dim(meta, 11.0))
                                                            .truncate(),
                                                    );
                                                    ui.add_space(3.0);
                                                    badge(ui, status, status);
                                                });
                                            })
                                            .response
                                            .interact(egui::Sense::click());
                                        if ep_resp.hovered() {
                                            ui.painter().rect_stroke(
                                                ep_resp.rect,
                                                Rounding::same(7.0),
                                                Stroke::new(1.2_f32, GOLD),
                                            );
                                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                        }
                                        if ep_resp.clicked() {
                                            open_show = Some((*sid, *sn));
                                        }
                                        ui.add_space(6.0);
                                    }
                                }
                            });
                        });
                }
            });
        });

        if let Some((sid, sn)) = open_show {
            self.selected_show_id = Some(sid);
            self.selected_season = Some(sn);
            self.tab = Tab::Library;
        }
    }

    fn render_requests(&mut self, ui: &mut Ui) {
        let tg_st = self.telegram.status();
        let portal_st = self.web_portal.status();

        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(text_bold("Requests", 26.0));
                ui.label(text_dim("Telegram bot & Web Request Portal approvals", 13.0));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if soft_btn(ui, "Configure in Settings").clicked() {
                    self.tab = Tab::Settings;
                }
            });
        });
        ui.add_space(12.0);

        let mut test_tg = false;
        ui.columns(2, |cols| {
            let w0 = cols[0].available_width();
            Frame::none()
                .fill(BG_CARD)
                .rounding(Rounding::same(10.0))
                .stroke(Stroke::new(1.0_f32, BORDER))
                .inner_margin(egui::Margin::symmetric(18.0, 15.0))
                .show(&mut cols[0], |ui| {
                    ui.set_width((w0 - 36.0).max(120.0));
                    ui.set_min_height(108.0);
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("TELEGRAM BOT")
                                    .family(font_bold())
                                    .size(11.5)
                                    .color(GOLD),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if tg_st.polling {
                                    badge(ui, "Polling active", "online");
                                } else if tg_st.enabled {
                                    badge(ui, "Check token", "error");
                                } else {
                                    badge(ui, "Disabled", "ignored");
                                }
                            });
                        });
                        ui.add_space(6.0);
                        ui.label(text_dim(
                            format!(
                                "Admin chats: {} · Request chats: {}",
                                tg_st.admin_chat_id_count, tg_st.request_chat_id_count
                            ),
                            12.5,
                        ));
                        if let Some(ref err) = tg_st.last_error {
                            ui.label(RichText::new(err).size(11.5).color(WARN_RED));
                        }
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(
                                    !self.tg_testing,
                                    egui::Button::new(
                                        RichText::new(if self.tg_testing {
                                            "Sending…"
                                        } else {
                                            "Send test message"
                                        })
                                        .family(font_semibold())
                                        .size(12.5),
                                    ),
                                )
                                .clicked()
                            {
                                test_tg = true;
                            }
                        });
                    });
                });

            let w1 = cols[1].available_width();
            Frame::none()
                .fill(BG_CARD)
                .rounding(Rounding::same(10.0))
                .stroke(Stroke::new(1.0_f32, BORDER))
                .inner_margin(egui::Margin::symmetric(18.0, 15.0))
                .show(&mut cols[1], |ui| {
                    ui.set_width((w1 - 36.0).max(120.0));
                    ui.set_min_height(108.0);
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("WEB REQUEST PORTAL")
                                    .family(font_bold())
                                    .size(11.5)
                                    .color(GOLD),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if portal_st.listening {
                                    badge(ui, "Listening", "online");
                                } else if portal_st.enabled {
                                    badge(ui, "Error", "error");
                                } else {
                                    badge(ui, "Disabled", "ignored");
                                }
                            });
                        });
                        ui.add_space(6.0);
                        ui.label(text_dim(
                            if portal_st.password_set {
                                "Admin password: configured (scrypt)"
                            } else {
                                "Admin password: not set yet"
                            },
                            12.5,
                        ));
                        if let Some(ref err) = portal_st.last_error {
                            ui.label(RichText::new(err).size(11.5).color(WARN_RED));
                        }
                        ui.add_space(8.0);
                        ui.horizontal_wrapped(|ui| {
                            for url in &portal_st.urls {
                                if soft_btn(ui, &format!("Open {}", url)).clicked() {
                                    let _ = open::that(url);
                                }
                            }
                        });
                    });
                });
        });

        if test_tg {
            let ctx = ui.ctx().clone();
            self.test_telegram(&ctx);
        }

        ui.add_space(16.0);
        let mut resolve_action: Option<(String, &'static str)> = None;

        ScrollArea::vertical().show(ui, |ui| {
            let pending: Vec<TelegramRequest> = self
                .data
                .telegram_requests
                .iter()
                .rev()
                .filter(|r| r.status == "pending")
                .cloned()
                .collect();
            let resolved: Vec<TelegramRequest> = self
                .data
                .telegram_requests
                .iter()
                .rev()
                .filter(|r| r.status != "pending")
                .take(50)
                .cloned()
                .collect();

            ui.label(
                RichText::new(format!("PENDING REQUESTS ({})", pending.len()))
                    .family(font_bold())
                    .size(11.5)
                    .color(GOLD),
            );
            ui.add_space(6.0);
            if pending.is_empty() {
                card(ui, |ui| {
                    ui.label(text_dim("No pending requests.", 13.0));
                });
            } else {
                for r in &pending {
                    card(ui, |ui| {
                        ui.horizontal(|ui| {
                            self.draw_poster(
                                ui,
                                r.poster_url.as_deref(),
                                Vec2::new(36.0, 54.0),
                                false,
                            );
                            ui.add_space(8.0);
                            ui.vertical(|ui| {
                                let yr = r.year.map(|y| format!(" ({})", y)).unwrap_or_default();
                                ui.label(text_semibold(format!("{}{}", r.title, yr), 14.5));
                                ui.horizontal(|ui| {
                                    badge(ui, &r.media_type, "info");
                                    ui.label(text_dim(
                                        format!(
                                            "from {} via {}",
                                            r.requester_name.as_deref().unwrap_or("User"),
                                            r.source.as_deref().unwrap_or("telegram")
                                        ),
                                        12.0,
                                    ));
                                });
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if danger_btn(ui, "Deny").clicked() {
                                    resolve_action = Some((r.id.clone(), "denied"));
                                }
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new("Approve")
                                                .family(font_semibold())
                                                .size(13.0)
                                                .color(Color32::from_rgb(16, 28, 18)),
                                        )
                                        .fill(OK_GREEN)
                                        .rounding(Rounding::same(7.0)),
                                    )
                                    .clicked()
                                {
                                    resolve_action = Some((r.id.clone(), "approved"));
                                }
                            });
                        });
                    });
                    ui.add_space(6.0);
                }
            }

            ui.add_space(16.0);
            ui.label(
                RichText::new(format!("RECENT HISTORY ({})", resolved.len()))
                    .family(font_bold())
                    .size(11.5)
                    .color(GOLD),
            );
            ui.add_space(6.0);

            let table_w = ui.available_width();
            Frame::none()
                .fill(BG_CARD)
                .rounding(Rounding::same(10.0))
                .stroke(Stroke::new(1.0_f32, BORDER))
                .inner_margin(0.0)
                .show(ui, |ui| {
                    ui.set_width(table_w);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        Frame::none()
                            .fill(BG_TABLE_HEAD)
                            .rounding(Rounding {
                                nw: 10.0,
                                ne: 10.0,
                                sw: 0.0,
                                se: 0.0,
                            })
                            .inner_margin(egui::Margin::symmetric(16.0, 10.0))
                            .show(ui, |ui| {
                                ui.set_width((table_w - 32.0).max(100.0));
                                ui.horizontal(|ui| {
                                    field_label(ui, "Title");
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        field_label(ui, "Status");
                                        ui.add_space(64.0);
                                        field_label(ui, "Requester");
                                    });
                                });
                            });

                        for r in &resolved {
                            divider(ui);
                            Frame::none()
                                .inner_margin(egui::Margin::symmetric(16.0, 10.0))
                                .show(ui, |ui| {
                                    ui.set_width((table_w - 32.0).max(100.0));
                                    ui.horizontal(|ui| {
                                        if r.poster_url.as_deref().is_some_and(|u| !u.is_empty()) {
                                            self.draw_poster(
                                                ui,
                                                r.poster_url.as_deref(),
                                                Vec2::new(26.0, 39.0),
                                                false,
                                            );
                                            ui.add_space(6.0);
                                        }
                                        ui.label(text_semibold(&r.title, 13.5));
                                        ui.add_space(4.0);
                                        badge(ui, &r.media_type, "ignored");
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            badge(ui, &r.status, &r.status);
                                            ui.add_space(16.0);
                                            ui.label(text_dim(
                                                r.requester_name.as_deref().unwrap_or("User"),
                                                12.5,
                                            ));
                                        });
                                    });
                                });
                        }
                    });
                });
        });

        if let Some((id, action)) = resolve_action {
            let ctx = ui.ctx().clone();
            self.resolve_request_by_id(&ctx, &id, action, None);
        }
    }

    fn render_live_tv(&mut self, ui: &mut Ui) {
        const PAGE_SIZE: usize = 100;
        const LIBRARY_MODES: [(&str, &str); 7] = [
            ("random-mix", "Random movies and episodes"),
            ("random-movies", "Random movies"),
            ("random-episodes", "Random episodes"),
            ("latest-mix", "Latest movies and episodes"),
            ("latest-movies", "Latest movies"),
            ("latest-episodes", "Latest episodes"),
            ("show", "One show, in order"),
        ];

        let st = self.live_tv.status();
        let mut persist_needed = false;
        let mut do_refresh = false;
        let mut pick_icon_for: Option<String> = None;
        let mut test_channel_id: Option<String> = None;
        let mut delete_id: Option<String> = None;

        // Expire transient "Copied" tag after 1.5s
        if let Some((_, at)) = self.livetv_copied_tag {
            if at.elapsed().as_secs_f32() > 1.5 {
                self.livetv_copied_tag = None;
            } else {
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
            }
        }
        let copied_tag = self.livetv_copied_tag.map(|(k, _)| k);

        // Top Page Header
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(text_bold("Live TV", 26.0));
                let sub = if st.listening {
                    let active_info = if st.active.is_empty() {
                        String::new()
                    } else {
                        let list: Vec<String> = st
                            .active
                            .iter()
                            .map(|(n, name)| format!("#{} {}", n, name))
                            .collect();
                        format!(" · watching: {}", list.join(", "))
                    };
                    format!(
                        "Tuner on {} · {}/{} tuners · {} EPG IDs · ffmpeg {}{}",
                        st.tuner_url,
                        st.tuners_in_use,
                        st.tuners,
                        st.epg_channel_count,
                        st.hw_encoder
                            .as_deref()
                            .unwrap_or(if st.ffmpeg_found { "ready" } else { "not found" }),
                        active_info
                    )
                } else if st.enabled {
                    "Tuner enabled — check server bind or error below".into()
                } else {
                    "Tuner off — enable Live TV in Settings → Live TV (Plex)".into()
                };
                ui.label(text_dim(sub, 12.5));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(
                        !self.livetv_refreshing,
                        egui::Button::new(
                            RichText::new(if self.livetv_refreshing {
                                "Refreshing…"
                            } else {
                                "Refresh playlist & EPG"
                            })
                            .family(font_semibold())
                            .size(13.0)
                            .color(GOLD_INK),
                        )
                        .fill(GOLD)
                        .stroke(Stroke::new(1.0_f32, GOLD))
                        .rounding(Rounding::same(7.0)),
                    )
                    .clicked()
                {
                    do_refresh = true;
                }
                if soft_btn(ui, "Server Settings").clicked() {
                    self.settings_section = SettingsSection::LiveTv;
                    self.tab = Tab::Settings;
                }
                if !st.ffmpeg_found {
                    if self.ffmpeg_downloading {
                        ui.label(text_dim(
                            format!(
                                "Downloading FFmpeg {}%…",
                                self.ffmpeg_progress.unwrap_or(0)
                            ),
                            12.0,
                        ));
                    } else if soft_btn(ui, "Install FFmpeg").clicked() {
                        let ctx = ui.ctx().clone();
                        self.start_ffmpeg_download(&ctx);
                    }
                }
            });
        });
        ui.add_space(10.0);

        // Dismissible stream/refresh error banner
        if let Some(ref err) = st.last_error {
            let w = ui.available_width();
            Frame::none()
                .fill(Color32::from_rgb(44, 19, 21))
                .rounding(Rounding::same(8.0))
                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(118, 46, 50)))
                .inner_margin(egui::Margin::symmetric(14.0, 10.0))
                .show(ui, |ui| {
                    ui.set_width((w - 28.0).max(100.0));
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(err).size(12.5).color(WARN_RED));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if small_soft_btn(ui, "Dismiss").clicked() {
                                self.live_tv.clear_error();
                            }
                        });
                    });
                });
            ui.add_space(8.0);
        }

        // Plex >400 enabled channels warning
        if st.enabled_count > 400 {
            let w = ui.available_width();
            Frame::none()
                .fill(GOLD_SOFT)
                .rounding(Rounding::same(8.0))
                .stroke(Stroke::new(1.0_f32, GOLD_DIM))
                .inner_margin(egui::Margin::symmetric(14.0, 9.0))
                .show(ui, |ui| {
                    ui.set_width((w - 28.0).max(100.0));
                    ui.label(
                        RichText::new(format!(
                            "Plex may struggle with more than ~400 enabled channels ({} currently enabled).",
                            st.enabled_count
                        ))
                        .size(12.5)
                        .color(GOLD),
                    );
                });
            ui.add_space(8.0);
        }

        // Compact Plex HDHomeRun Connection Card
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(text_semibold("Plex Live TV & DVR Connection", 14.0));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if st.listening {
                        badge(ui, "HDHomeRun ONLINE", "online");
                    } else if st.enabled {
                        badge(ui, "Bind error", "error");
                    } else {
                        badge(ui, "Disabled", "ignored");
                    }
                });
            });
            ui.add_space(4.0);
            ui.label(text_dim(
                "Plex Pass → Settings → Live TV & DVR → Set Up Plex DVR → \"Don't see your HDHomeRun?\" → paste the Tuner URL, then add the XMLTV Guide URL.",
                11.8,
            ));
            ui.add_space(8.0);
            ui.columns(2, |cols| {
                cols[0].vertical(|ui| {
                    field_label(ui, "Tuner URL");
                    ui.horizontal(|ui| {
                        Frame::none()
                            .fill(BG_INPUT)
                            .rounding(Rounding::same(6.0))
                            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                            .inner_margin(egui::Margin::symmetric(10.0, 6.0))
                            .show(ui, |ui| {
                                ui.label(text_mono(&st.tuner_url, 12.0, TEXT_PRIMARY));
                            });
                        if small_soft_btn(
                            ui,
                            if copied_tag == Some("tuner") { "Copied" } else { "Copy" },
                        )
                        .clicked()
                        {
                            ui.output_mut(|o| o.copied_text = st.tuner_url.clone());
                            self.livetv_copied_tag = Some(("tuner", std::time::Instant::now()));
                        }
                        if small_ghost_btn(ui, "Open").clicked() {
                            let _ = open::that(&st.tuner_url);
                        }
                    });
                });
                cols[1].vertical(|ui| {
                    field_label(ui, "XMLTV Guide URL");
                    ui.horizontal(|ui| {
                        Frame::none()
                            .fill(BG_INPUT)
                            .rounding(Rounding::same(6.0))
                            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                            .inner_margin(egui::Margin::symmetric(10.0, 6.0))
                            .show(ui, |ui| {
                                ui.label(text_mono(&st.xmltv_url, 12.0, TEXT_PRIMARY));
                            });
                        if small_soft_btn(
                            ui,
                            if copied_tag == Some("xmltv") { "Copied" } else { "Copy" },
                        )
                        .clicked()
                        {
                            ui.output_mut(|o| o.copied_text = st.xmltv_url.clone());
                            self.livetv_copied_tag = Some(("xmltv", std::time::Instant::now()));
                        }
                        if small_ghost_btn(ui, "Open").clicked() {
                            let _ = open::that(&st.xmltv_url);
                        }
                    });
                });
            });
        });

        ui.add_space(12.0);

        // Compute channel stats for sub-tab badges
        let custom_count = self
            .data
            .live_tv_lineup
            .iter()
            .filter(|c| live_tv::is_library_channel(c))
            .count();
        let iptv_total = self.data.live_tv_lineup.len().saturating_sub(custom_count);
        let iptv_enabled = self
            .data
            .live_tv_lineup
            .iter()
            .filter(|c| !live_tv::is_library_channel(c) && c.enabled)
            .count();
        let src_badge = match self.data.settings.live_tv_source_type.as_str() {
            "m3u" => "M3U",
            "xtream" => "Xtream",
            "direct" => "Direct",
            _ => "None",
        };

        // Clean Segmented Sub-Tab Navigation
        ui.horizontal(|ui| {
            let iptv_cnt = format!("{}/{}", iptv_enabled, iptv_total);
            if subtab_pill(
                ui,
                self.livetv_tab == LiveTvSubTab::Iptv,
                "IPTV Channels",
                Some(&iptv_cnt),
            )
            .clicked()
            {
                self.livetv_tab = LiveTvSubTab::Iptv;
            }
            let cust_cnt = custom_count.to_string();
            if subtab_pill(
                ui,
                self.livetv_tab == LiveTvSubTab::Custom,
                "Custom Library Channels",
                Some(&cust_cnt),
            )
            .clicked()
            {
                self.livetv_tab = LiveTvSubTab::Custom;
            }
            if subtab_pill(
                ui,
                self.livetv_tab == LiveTvSubTab::Source,
                "Source & EPG",
                Some(src_badge),
            )
            .clicked()
            {
                self.livetv_tab = LiveTvSubTab::Source;
            }
        });
        ui.add_space(12.0);

        match self.livetv_tab {
            // ===============================================================
            // SUB-TAB 1: IPTV CHANNELS (Group filter, Bulk actions, Pagination,
            // Inline Rename, Icon picker, EPG ID + Searchable Picker, Fake EPG, Test)
            // ===============================================================
            LiveTvSubTab::Iptv => {
                // Collect sorted unique IPTV groups
                let mut group_set: Vec<String> = self
                    .data
                    .live_tv_lineup
                    .iter()
                    .filter(|c| !live_tv::is_library_channel(c) && !c.group.trim().is_empty())
                    .map(|c| c.group.clone())
                    .collect();
                group_set.sort_by(|a, b| a.to_ascii_lowercase().cmp(&b.to_ascii_lowercase()));
                group_set.dedup();
                if !self.livetv_group.is_empty() && !group_set.contains(&self.livetv_group) {
                    self.livetv_group.clear();
                }

                // Filter bar
                ui.horizontal_wrapped(|ui| {
                    let prev_q = self.livetv_search.clone();
                    ui.add(input_singleline(
                        &mut self.livetv_search,
                        "Search channels, group, or EPG ID…",
                        250.0,
                    ));
                    if self.livetv_search != prev_q {
                        self.livetv_page = 0;
                    }

                    let prev_g = self.livetv_group.clone();
                    egui::ComboBox::from_id_salt("ltv_group_filter")
                        .width(190.0)
                        .selected_text(if self.livetv_group.is_empty() {
                            "All groups"
                        } else {
                            &self.livetv_group
                        })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut self.livetv_group, String::new(), "All groups");
                            for g in &group_set {
                                ui.selectable_value(&mut self.livetv_group, g.clone(), g);
                            }
                        });
                    if self.livetv_group != prev_g {
                        self.livetv_page = 0;
                    }

                    ui.add_space(6.0);
                    if toggle_switch(ui, &mut self.livetv_only_enabled).changed() {
                        self.livetv_page = 0;
                    }
                    ui.label(text_dim("Enabled only", 12.5));
                });

                ui.add_space(8.0);

                // Compute matching IPTV indices
                let q = self.livetv_search.trim().to_ascii_lowercase();
                let visible_indices: Vec<usize> = self
                    .data
                    .live_tv_lineup
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| {
                        if live_tv::is_library_channel(c) {
                            return false;
                        }
                        if self.livetv_only_enabled && !c.enabled {
                            return false;
                        }
                        if !self.livetv_group.is_empty() && c.group != self.livetv_group {
                            return false;
                        }
                        if !q.is_empty() {
                            let hay = format!("{} {} {}", c.name, c.group, c.tvg_id)
                                .to_ascii_lowercase();
                            if !hay.contains(&q) {
                                return false;
                            }
                        }
                        true
                    })
                    .map(|(idx, _)| idx)
                    .collect();

                let total_vis = visible_indices.len();
                let page_count = ((total_vis + PAGE_SIZE - 1) / PAGE_SIZE).max(1);
                if self.livetv_page >= page_count {
                    self.livetv_page = page_count - 1;
                }
                let start = self.livetv_page * PAGE_SIZE;
                let end = (start + PAGE_SIZE).min(total_vis);
                let page_indices: Vec<usize> = visible_indices[start..end].to_vec();

                // Bulk actions + Pagination bar
                ui.horizontal_wrapped(|ui| {
                    if small_soft_btn(ui, "Enable visible").clicked() && !visible_indices.is_empty()
                    {
                        for &i in &visible_indices {
                            self.data.live_tv_lineup[i].enabled = true;
                        }
                        persist_needed = true;
                    }
                    if small_soft_btn(ui, "Disable visible").clicked()
                        && !visible_indices.is_empty()
                    {
                        for &i in &visible_indices {
                            self.data.live_tv_lineup[i].enabled = false;
                        }
                        persist_needed = true;
                    }
                    if small_soft_btn(ui, "Fake EPG on visible").clicked()
                        && !visible_indices.is_empty()
                    {
                        for &i in &visible_indices {
                            self.data.live_tv_lineup[i].fake_epg = Some(true);
                        }
                        persist_needed = true;
                    }
                    if small_soft_btn(ui, "Clear fake on visible").clicked()
                        && !visible_indices.is_empty()
                    {
                        for &i in &visible_indices {
                            self.data.live_tv_lineup[i].fake_epg = Some(false);
                        }
                        persist_needed = true;
                    }

                    if total_vis > PAGE_SIZE {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .add_enabled(
                                    self.livetv_page + 1 < page_count,
                                    egui::Button::new("Next →").rounding(Rounding::same(6.0)),
                                )
                                .clicked()
                            {
                                self.livetv_page += 1;
                            }
                            ui.label(text_mono(
                                format!("Page {}/{}", self.livetv_page + 1, page_count),
                                11.5,
                                TEXT_SECONDARY,
                            ));
                            if ui
                                .add_enabled(
                                    self.livetv_page > 0,
                                    egui::Button::new("← Prev").rounding(Rounding::same(6.0)),
                                )
                                .clicked()
                            {
                                self.livetv_page -= 1;
                            }
                            ui.label(text_muted(
                                format!("Showing {}–{} of {}", start + 1, end, total_vis),
                                11.5,
                            ));
                        });
                    }
                });

                ui.add_space(8.0);

                if iptv_total == 0 {
                    card(ui, |ui| {
                        ui.add_space(20.0);
                        ui.vertical_centered(|ui| {
                            ui.label(text_semibold("No IPTV channels yet", 15.5));
                            ui.add_space(4.0);
                            ui.label(text_dim(
                                "Configure an M3U playlist, Xtream Codes account, or Direct URL in the Source & EPG tab, then click Refresh playlist & EPG.",
                                12.5,
                            ));
                            ui.add_space(10.0);
                            if primary_btn(ui, "Configure Source & EPG").clicked() {
                                self.livetv_tab = LiveTvSubTab::Source;
                            }
                        });
                        ui.add_space(20.0);
                    });
                } else if page_indices.is_empty() {
                    card(ui, |ui| {
                        ui.label(text_dim(
                            "No matching channels — try clearing your search, group, or Enabled only filter.",
                            13.0,
                        ));
                    });
                } else {
                    let table_w = ui.available_width();
                    let pad_x = 14.0_f32;
                    let col_gap = 10.0_f32;
                    let w_on = 32.0_f32;
                    let w_num = 62.0_f32;
                    let w_icon = 66.0_f32;
                    let w_group = 118.0_f32;
                    let w_epg = 186.0_f32;
                    let w_fake = 44.0_f32;
                    let w_test = 62.0_f32;
                    let w_name = (table_w
                        - pad_x * 2.0
                        - w_on
                        - w_num
                        - w_icon
                        - w_group
                        - w_epg
                        - w_fake
                        - w_test
                        - col_gap * 7.0)
                        .max(150.0);

                    let x_on = pad_x;
                    let x_num = x_on + w_on + col_gap;
                    let x_icon = x_num + w_num + col_gap;
                    let x_name = x_icon + w_icon + col_gap;
                    let x_group = x_name + w_name + col_gap;
                    let x_epg = x_group + w_group + col_gap;
                    let x_fake = x_epg + w_epg + col_gap;
                    let x_test = x_fake + w_fake + col_gap;

                    let col_r = |base: egui::Rect, dx: f32, w: f32| {
                        egui::Rect::from_min_size(
                            egui::pos2(base.left() + dx, base.top()),
                            Vec2::new(w, base.height()),
                        )
                    };

                    ScrollArea::vertical().show(ui, |ui| {
                        Frame::none()
                            .fill(BG_CARD)
                            .rounding(Rounding::same(10.0))
                            .stroke(Stroke::new(1.0_f32, BORDER))
                            .inner_margin(0.0)
                            .show(ui, |ui| {
                                ui.set_width(table_w);
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 0.0;

                                    // Header row
                                    let (hdr_r, _) = ui.allocate_exact_size(
                                        Vec2::new(table_w, 34.0),
                                        egui::Sense::hover(),
                                    );
                                    ui.painter().rect_filled(
                                        hdr_r,
                                        Rounding {
                                            nw: 10.0,
                                            ne: 10.0,
                                            sw: 0.0,
                                            se: 0.0,
                                        },
                                        BG_TABLE_HEAD,
                                    );
                                    for (dx, w, lbl, right_align) in [
                                        (x_on, w_on, "ON", false),
                                        (x_num, w_num, "#", false),
                                        (x_icon, w_icon, "ICON", false),
                                        (x_name, w_name, "CHANNEL NAME", false),
                                        (x_group, w_group, "GROUP", false),
                                        (x_epg, w_epg, "EPG ID", false),
                                        (x_fake, w_fake, "FAKE", false),
                                        (x_test, w_test, "TEST", true),
                                    ] {
                                        ui.allocate_new_ui(
                                            egui::UiBuilder::new().max_rect(col_r(hdr_r, dx, w)),
                                            |ui| {
                                                if right_align {
                                                    ui.with_layout(
                                                        Layout::right_to_left(Align::Center),
                                                        |ui| {
                                                            field_label(ui, lbl);
                                                        },
                                                    );
                                                } else {
                                                    ui.horizontal_centered(|ui| {
                                                        field_label(ui, lbl);
                                                    });
                                                }
                                            },
                                        );
                                    }

                                    for (row_pos, &ch_idx) in page_indices.iter().enumerate() {
                                        divider(ui);
                                        let ch_id = self.data.live_tv_lineup[ch_idx].id.clone();
                                        let is_testing = self.livetv_testing.contains(&ch_id);
                                        let test_res = self.livetv_test_results.get(&ch_id).cloned();
                                        let has_sub = is_testing || test_res.is_some();
                                        let row_h = if has_sub { 58.0 } else { 44.0 };
                                        let is_last = row_pos + 1 == page_indices.len();
                                        let row_round = if is_last {
                                            Rounding {
                                                nw: 0.0,
                                                ne: 0.0,
                                                sw: 10.0,
                                                se: 10.0,
                                            }
                                        } else {
                                            Rounding::ZERO
                                        };

                                        let (row_r, row_resp) = ui.allocate_exact_size(
                                            Vec2::new(table_w, row_h),
                                            egui::Sense::hover(),
                                        );
                                        if row_resp.hovered() {
                                            ui.painter().rect_filled(
                                                row_r,
                                                row_round,
                                                BG_ROW_HOVER,
                                            );
                                        } else if row_pos % 2 == 1 {
                                            ui.painter().rect_filled(
                                                row_r,
                                                row_round,
                                                Color32::from_rgb(26, 27, 33),
                                            );
                                        }

                                        // Resolve icon URL / local icon path before mutable borrow of channel
                                        let icon_src = live_tv::find_icon_file(&ch_id)
                                            .map(|p| p.to_string_lossy().to_string())
                                            .or_else(|| {
                                                let l = &self.data.live_tv_lineup[ch_idx].logo;
                                                if l.starts_with("http://")
                                                    || l.starts_with("https://")
                                                {
                                                    Some(l.clone())
                                                } else {
                                                    None
                                                }
                                            });

                                        // 1. ON checkbox
                                        ui.allocate_new_ui(
                                            egui::UiBuilder::new().max_rect(col_r(row_r, x_on, w_on)),
                                            |ui| {
                                                ui.horizontal_centered(|ui| {
                                                    if ui
                                                        .checkbox(
                                                            &mut self.data.live_tv_lineup[ch_idx]
                                                                .enabled,
                                                            "",
                                                        )
                                                        .changed()
                                                    {
                                                        persist_needed = true;
                                                    }
                                                });
                                            },
                                        );

                                        // 2. Channel Number (#)
                                        ui.allocate_new_ui(
                                            egui::UiBuilder::new()
                                                .max_rect(col_r(row_r, x_num, w_num)),
                                            |ui| {
                                                ui.horizontal_centered(|ui| {
                                                    if num_edit_i32(
                                                        ui,
                                                        &format!("ltv_num_{}", ch_id),
                                                        &mut self.data.live_tv_lineup[ch_idx]
                                                            .number,
                                                        1,
                                                        99999,
                                                        54.0,
                                                    ) {
                                                        persist_needed = true;
                                                    }
                                                });
                                            },
                                        );

                                        // 3. Icon thumbnail + local file picker
                                        ui.allocate_new_ui(
                                            egui::UiBuilder::new()
                                                .max_rect(col_r(row_r, x_icon, w_icon)),
                                            |ui| {
                                                ui.horizontal_centered(|ui| {
                                                    ui.spacing_mut().item_spacing.x = 5.0;
                                                    self.draw_poster(
                                                        ui,
                                                        icon_src.as_deref(),
                                                        Vec2::new(28.0, 28.0),
                                                        false,
                                                    );
                                                    if small_soft_btn(ui, "…")
                                                        .on_hover_text("Choose local icon image")
                                                        .clicked()
                                                    {
                                                        pick_icon_for = Some(ch_id.clone());
                                                    }
                                                });
                                            },
                                        );

                                        // 4. Editable Name (+ inline test result line)
                                        ui.allocate_new_ui(
                                            egui::UiBuilder::new()
                                                .max_rect(col_r(row_r, x_name, w_name)),
                                            |ui| {
                                                if has_sub {
                                                    ui.vertical(|ui| {
                                                        ui.add_space(5.0);
                                                        ui.spacing_mut().item_spacing.y = 2.0;
                                                        let resp = ui.add(
                                                            egui::TextEdit::singleline(
                                                                &mut self.data.live_tv_lineup
                                                                    [ch_idx]
                                                                    .name,
                                                            )
                                                            .margin(egui::Margin::symmetric(
                                                                8.0, 4.0,
                                                            ))
                                                            .desired_width(w_name - 4.0),
                                                        );
                                                        if resp.lost_focus() {
                                                            persist_needed = true;
                                                        }
                                                        if is_testing {
                                                            ui.label(text_dim(
                                                                "Testing stream…",
                                                                10.5,
                                                            ));
                                                        } else if let Some(ref tr) = test_res {
                                                            ui.add(
                                                                egui::Label::new(
                                                                    RichText::new(&tr.detail)
                                                                        .size(10.5)
                                                                        .color(if tr.ok {
                                                                            OK_GREEN
                                                                        } else {
                                                                            WARN_RED
                                                                        }),
                                                                )
                                                                .truncate(),
                                                            );
                                                        }
                                                    });
                                                } else {
                                                    ui.horizontal_centered(|ui| {
                                                        let resp = ui.add(
                                                            egui::TextEdit::singleline(
                                                                &mut self.data.live_tv_lineup
                                                                    [ch_idx]
                                                                    .name,
                                                            )
                                                            .margin(egui::Margin::symmetric(
                                                                8.0, 4.5,
                                                            ))
                                                            .desired_width(w_name - 4.0),
                                                        );
                                                        if resp.lost_focus() {
                                                            persist_needed = true;
                                                        }
                                                    });
                                                }
                                            },
                                        );

                                        // 5. Group
                                        ui.allocate_new_ui(
                                            egui::UiBuilder::new()
                                                .max_rect(col_r(row_r, x_group, w_group)),
                                            |ui| {
                                                ui.horizontal_centered(|ui| {
                                                    let grp =
                                                        self.data.live_tv_lineup[ch_idx].group.as_str();
                                                    ui.add(
                                                        egui::Label::new(text_dim(
                                                            if grp.is_empty() { "—" } else { grp },
                                                            11.5,
                                                        ))
                                                        .truncate(),
                                                    );
                                                });
                                            },
                                        );

                                        // 6. EPG ID input + searchable EPG Picker button
                                        ui.allocate_new_ui(
                                            egui::UiBuilder::new()
                                                .max_rect(col_r(row_r, x_epg, w_epg)),
                                            |ui| {
                                                ui.horizontal_centered(|ui| {
                                                    ui.spacing_mut().item_spacing.x = 4.0;
                                                    let epg_resp = ui.add(
                                                        egui::TextEdit::singleline(
                                                            &mut self.data.live_tv_lineup[ch_idx]
                                                                .tvg_id,
                                                        )
                                                        .hint_text("guide id")
                                                        .font(egui::TextStyle::Monospace)
                                                        .margin(egui::Margin::symmetric(7.0, 4.5))
                                                        .desired_width((w_epg - 58.0).max(80.0)),
                                                    );
                                                    if epg_resp.changed() {
                                                        self.data.live_tv_lineup[ch_idx]
                                                            .epg_custom = Some(true);
                                                    }
                                                    if epg_resp.lost_focus() {
                                                        persist_needed = true;
                                                    }
                                                    if small_soft_btn(ui, "Pick")
                                                        .on_hover_text("Pick from loaded XMLTV EPG IDs")
                                                        .clicked()
                                                    {
                                                        self.livetv_epg_picker_for =
                                                            Some(ch_id.clone());
                                                        self.livetv_epg_picker_query.clear();
                                                    }
                                                });
                                            },
                                        );

                                        // 7. Per-channel Fake EPG checkbox
                                        ui.allocate_new_ui(
                                            egui::UiBuilder::new()
                                                .max_rect(col_r(row_r, x_fake, w_fake)),
                                            |ui| {
                                                ui.horizontal_centered(|ui| {
                                                    let mut fake = self.data.live_tv_lineup[ch_idx]
                                                        .fake_epg
                                                        .unwrap_or(false);
                                                    if ui
                                                        .checkbox(&mut fake, "")
                                                        .on_hover_text(
                                                            "Always use a repeating fake Live guide",
                                                        )
                                                        .changed()
                                                    {
                                                        self.data.live_tv_lineup[ch_idx].fake_epg =
                                                            Some(fake);
                                                        persist_needed = true;
                                                    }
                                                });
                                            },
                                        );

                                        // 8. Async Stream Test button
                                        ui.allocate_new_ui(
                                            egui::UiBuilder::new()
                                                .max_rect(col_r(row_r, x_test, w_test)),
                                            |ui| {
                                                ui.with_layout(
                                                    Layout::right_to_left(Align::Center),
                                                    |ui| {
                                                        if is_testing {
                                                            ui.label(text_dim("…", 12.0));
                                                        } else if small_soft_btn(ui, "Test")
                                                            .clicked()
                                                        {
                                                            test_channel_id = Some(ch_id.clone());
                                                        }
                                                    },
                                                );
                                            },
                                        );
                                    }
                                });
                            });
                        ui.add_space(16.0);
                    });
                }
            }

            // ===============================================================
            // SUB-TAB 2: CUSTOM LIBRARY CHANNELS (Create + Aligned Table with
            // Live Now Playing, Inline Rename, Icon Picker, Test, Remove)
            // ===============================================================
            LiveTvSubTab::Custom => {
                let mut add_lib_ch = false;
                let enc_label = st.hw_encoder.as_deref().unwrap_or("auto");
                section_card(
                    ui,
                    "Create Custom Library Channel",
                    Some(&format!(
                        "Plays files already in your TV and Movie libraries on a continuous schedule. H.264 copies directly; HEVC/other codecs use your verified GPU encoder ({}).",
                        enc_label
                    )),
                    None,
                    |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.add(input_singleline(
                                &mut self.new_lib_ch_name,
                                "Channel name (e.g. Nightfeed Mix)",
                                230.0,
                            ));
                            let cur_lbl = LIBRARY_MODES
                                .iter()
                                .find(|(id, _)| *id == self.new_lib_ch_mode)
                                .map(|(_, l)| *l)
                                .unwrap_or("Random movies and episodes");
                            egui::ComboBox::from_id_salt("lib_ch_mode")
                                .width(220.0)
                                .selected_text(cur_lbl)
                                .show_ui(ui, |ui| {
                                    for (val, lbl) in LIBRARY_MODES {
                                        ui.selectable_value(
                                            &mut self.new_lib_ch_mode,
                                            val.into(),
                                            lbl,
                                        );
                                    }
                                });
                            if self.new_lib_ch_mode == "show" {
                                let sel_name = self
                                    .new_lib_ch_show_id
                                    .and_then(|id| self.data.shows.iter().find(|s| s.tmdb_id == id))
                                    .map(|s| s.name.clone())
                                    .unwrap_or_else(|| "Choose a show…".into());
                                egui::ComboBox::from_id_salt("lib_ch_show")
                                    .width(210.0)
                                    .selected_text(sel_name)
                                    .show_ui(ui, |ui| {
                                        for s in &self.data.shows {
                                            ui.selectable_value(
                                                &mut self.new_lib_ch_show_id,
                                                Some(s.tmdb_id),
                                                &s.name,
                                            );
                                        }
                                    });
                            }
                            let can_add =
                                self.new_lib_ch_mode != "show" || self.new_lib_ch_show_id.is_some();
                            if ui
                                .add_enabled(
                                    can_add,
                                    egui::Button::new(
                                        RichText::new("+ Add channel")
                                            .family(font_semibold())
                                            .size(13.0)
                                            .color(GOLD_INK),
                                    )
                                    .fill(GOLD)
                                    .rounding(Rounding::same(7.0)),
                                )
                                .clicked()
                            {
                                add_lib_ch = true;
                            }
                        });
                    },
                );

                if add_lib_ch {
                    let name = if self.new_lib_ch_name.trim().is_empty() {
                        "Nightfeed Mix".to_string()
                    } else {
                        self.new_lib_ch_name.trim().to_string()
                    };
                    let next_num = self
                        .data
                        .live_tv_lineup
                        .iter()
                        .map(|c| c.number)
                        .max()
                        .unwrap_or(0)
                        + 1;
                    let id = format!("lib-{}", Utc::now().timestamp_millis());
                    let ch = LiveTvChannel {
                        id: id.clone(),
                        name: name.clone(),
                        number: next_num,
                        group: "Nightfeed".into(),
                        logo: String::new(),
                        tvg_id: format!("nf-{}", id),
                        url: format!("nightfeed://library/{}", id),
                        enabled: true,
                        kind: Some("library".into()),
                        library_mode: Some(self.new_lib_ch_mode.clone()),
                        show_tmdb_id: if self.new_lib_ch_mode == "show" {
                            self.new_lib_ch_show_id
                        } else {
                            None
                        },
                        epg_custom: Some(true),
                        ..Default::default()
                    };
                    self.data.live_tv_lineup.insert(0, ch);
                    self.new_lib_ch_name = "Nightfeed Mix".into();
                    persist_needed = true;
                    self.set_toast(format!("Added custom channel: {}", name), false);
                }

                ui.add_space(12.0);

                let custom_indices: Vec<usize> = self
                    .data
                    .live_tv_lineup
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| live_tv::is_library_channel(c))
                    .map(|(i, _)| i)
                    .collect();

                if custom_indices.is_empty() {
                    card(ui, |ui| {
                        ui.label(text_dim(
                            "No custom library channels yet — create one above to stream your TV shows or movies as a 24/7 Plex Live TV channel.",
                            13.0,
                        ));
                    });
                } else {
                    let table_w = ui.available_width();
                    let pad_x = 14.0_f32;
                    let col_gap = 10.0_f32;
                    let w_on = 32.0_f32;
                    let w_num = 62.0_f32;
                    let w_icon = 66.0_f32;
                    let w_plays = 175.0_f32;
                    let w_act = 136.0_f32;
                    let rem = (table_w
                        - pad_x * 2.0
                        - w_on
                        - w_num
                        - w_icon
                        - w_plays
                        - w_act
                        - col_gap * 6.0)
                        .max(260.0);
                    let w_name = (rem * 0.42).max(130.0);
                    let w_now = (rem - w_name).max(130.0);

                    let x_on = pad_x;
                    let x_num = x_on + w_on + col_gap;
                    let x_icon = x_num + w_num + col_gap;
                    let x_name = x_icon + w_icon + col_gap;
                    let x_plays = x_name + w_name + col_gap;
                    let x_now = x_plays + w_plays + col_gap;
                    let x_act = x_now + w_now + col_gap;

                    let col_r = |base: egui::Rect, dx: f32, w: f32| {
                        egui::Rect::from_min_size(
                            egui::pos2(base.left() + dx, base.top()),
                            Vec2::new(w, base.height()),
                        )
                    };

                    ScrollArea::vertical().show(ui, |ui| {
                        Frame::none()
                            .fill(BG_CARD)
                            .rounding(Rounding::same(10.0))
                            .stroke(Stroke::new(1.0_f32, BORDER))
                            .inner_margin(0.0)
                            .show(ui, |ui| {
                                ui.set_width(table_w);
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 0.0;

                                    let (hdr_r, _) = ui.allocate_exact_size(
                                        Vec2::new(table_w, 34.0),
                                        egui::Sense::hover(),
                                    );
                                    ui.painter().rect_filled(
                                        hdr_r,
                                        Rounding {
                                            nw: 10.0,
                                            ne: 10.0,
                                            sw: 0.0,
                                            se: 0.0,
                                        },
                                        BG_TABLE_HEAD,
                                    );
                                    for (dx, w, lbl, right_align) in [
                                        (x_on, w_on, "ON", false),
                                        (x_num, w_num, "#", false),
                                        (x_icon, w_icon, "ICON", false),
                                        (x_name, w_name, "NAME", false),
                                        (x_plays, w_plays, "PLAYS", false),
                                        (x_now, w_now, "NOW PLAYING", false),
                                        (x_act, w_act, "ACTIONS", true),
                                    ] {
                                        ui.allocate_new_ui(
                                            egui::UiBuilder::new().max_rect(col_r(hdr_r, dx, w)),
                                            |ui| {
                                                if right_align {
                                                    ui.with_layout(
                                                        Layout::right_to_left(Align::Center),
                                                        |ui| {
                                                            field_label(ui, lbl);
                                                        },
                                                    );
                                                } else {
                                                    ui.horizontal_centered(|ui| {
                                                        field_label(ui, lbl);
                                                    });
                                                }
                                            },
                                        );
                                    }

                                    for (row_pos, &ch_idx) in custom_indices.iter().enumerate() {
                                        divider(ui);
                                        let ch_id = self.data.live_tv_lineup[ch_idx].id.clone();
                                        let is_testing = self.livetv_testing.contains(&ch_id);
                                        let test_res = self.livetv_test_results.get(&ch_id).cloned();
                                        let has_sub = is_testing || test_res.is_some();
                                        let row_h = if has_sub { 58.0 } else { 46.0 };
                                        let is_last = row_pos + 1 == custom_indices.len();
                                        let row_round = if is_last {
                                            Rounding {
                                                nw: 0.0,
                                                ne: 0.0,
                                                sw: 10.0,
                                                se: 10.0,
                                            }
                                        } else {
                                            Rounding::ZERO
                                        };
                                        let (row_r, row_resp) = ui.allocate_exact_size(
                                            Vec2::new(table_w, row_h),
                                            egui::Sense::hover(),
                                        );
                                        if row_resp.hovered() {
                                            ui.painter().rect_filled(
                                                row_r,
                                                row_round,
                                                BG_ROW_HOVER,
                                            );
                                        } else if row_pos % 2 == 1 {
                                            ui.painter().rect_filled(
                                                row_r,
                                                row_round,
                                                Color32::from_rgb(26, 27, 33),
                                            );
                                        }

                                        let icon_src = live_tv::find_icon_file(&ch_id)
                                            .map(|p| p.to_string_lossy().to_string())
                                            .or_else(|| {
                                                let l = &self.data.live_tv_lineup[ch_idx].logo;
                                                if l.starts_with("http://")
                                                    || l.starts_with("https://")
                                                {
                                                    Some(l.clone())
                                                } else {
                                                    None
                                                }
                                            });
                                        let mode_id = self.data.live_tv_lineup[ch_idx]
                                            .library_mode
                                            .clone()
                                            .unwrap_or_else(|| "random-mix".into());
                                        let mut plays_lbl = LIBRARY_MODES
                                            .iter()
                                            .find(|(id, _)| *id == mode_id)
                                            .map(|(_, l)| (*l).to_string())
                                            .unwrap_or(mode_id.clone());
                                        if mode_id == "show" {
                                            if let Some(sid) =
                                                self.data.live_tv_lineup[ch_idx].show_tmdb_id
                                            {
                                                if let Some(sh) = self
                                                    .data
                                                    .shows
                                                    .iter()
                                                    .find(|s| s.tmdb_id == sid)
                                                {
                                                    plays_lbl = format!("Show · {}", sh.name);
                                                }
                                            }
                                        }
                                        let now_playing = st
                                            .library_now_playing
                                            .get(&ch_id)
                                            .cloned()
                                            .unwrap_or_else(|| "—".into());

                                        // ON
                                        ui.allocate_new_ui(
                                            egui::UiBuilder::new().max_rect(col_r(row_r, x_on, w_on)),
                                            |ui| {
                                                ui.horizontal_centered(|ui| {
                                                    if ui
                                                        .checkbox(
                                                            &mut self.data.live_tv_lineup[ch_idx]
                                                                .enabled,
                                                            "",
                                                        )
                                                        .changed()
                                                    {
                                                        persist_needed = true;
                                                    }
                                                });
                                            },
                                        );

                                        // #
                                        ui.allocate_new_ui(
                                            egui::UiBuilder::new()
                                                .max_rect(col_r(row_r, x_num, w_num)),
                                            |ui| {
                                                ui.horizontal_centered(|ui| {
                                                    if num_edit_i32(
                                                        ui,
                                                        &format!("ltv_cnum_{}", ch_id),
                                                        &mut self.data.live_tv_lineup[ch_idx]
                                                            .number,
                                                        1,
                                                        99999,
                                                        54.0,
                                                    ) {
                                                        persist_needed = true;
                                                    }
                                                });
                                            },
                                        );

                                        // Icon
                                        ui.allocate_new_ui(
                                            egui::UiBuilder::new()
                                                .max_rect(col_r(row_r, x_icon, w_icon)),
                                            |ui| {
                                                ui.horizontal_centered(|ui| {
                                                    ui.spacing_mut().item_spacing.x = 5.0;
                                                    self.draw_poster(
                                                        ui,
                                                        icon_src.as_deref(),
                                                        Vec2::new(28.0, 28.0),
                                                        false,
                                                    );
                                                    if small_soft_btn(ui, "…")
                                                        .on_hover_text("Choose local icon image")
                                                        .clicked()
                                                    {
                                                        pick_icon_for = Some(ch_id.clone());
                                                    }
                                                });
                                            },
                                        );

                                        // Name
                                        ui.allocate_new_ui(
                                            egui::UiBuilder::new()
                                                .max_rect(col_r(row_r, x_name, w_name)),
                                            |ui| {
                                                ui.horizontal_centered(|ui| {
                                                    let resp = ui.add(
                                                        egui::TextEdit::singleline(
                                                            &mut self.data.live_tv_lineup[ch_idx]
                                                                .name,
                                                        )
                                                        .margin(egui::Margin::symmetric(8.0, 4.5))
                                                        .desired_width(w_name - 4.0),
                                                    );
                                                    if resp.lost_focus() {
                                                        persist_needed = true;
                                                    }
                                                });
                                            },
                                        );

                                        // Plays
                                        ui.allocate_new_ui(
                                            egui::UiBuilder::new()
                                                .max_rect(col_r(row_r, x_plays, w_plays)),
                                            |ui| {
                                                ui.horizontal_centered(|ui| {
                                                    ui.add(
                                                        egui::Label::new(text_dim(&plays_lbl, 12.0))
                                                            .truncate(),
                                                    );
                                                });
                                            },
                                        );

                                        // Now Playing (+ inline Test detail)
                                        ui.allocate_new_ui(
                                            egui::UiBuilder::new()
                                                .max_rect(col_r(row_r, x_now, w_now)),
                                            |ui| {
                                                if has_sub {
                                                    ui.vertical(|ui| {
                                                        ui.add_space(7.0);
                                                        ui.spacing_mut().item_spacing.y = 2.0;
                                                        ui.add(
                                                            egui::Label::new(text_semibold(
                                                                &now_playing,
                                                                12.0,
                                                            ))
                                                            .truncate(),
                                                        );
                                                        if is_testing {
                                                            ui.label(text_dim(
                                                                "Probing file & encoder…",
                                                                10.5,
                                                            ));
                                                        } else if let Some(ref tr) = test_res {
                                                            ui.add(
                                                                egui::Label::new(
                                                                    RichText::new(&tr.detail)
                                                                        .size(10.5)
                                                                        .color(if tr.ok {
                                                                            OK_GREEN
                                                                        } else {
                                                                            WARN_RED
                                                                        }),
                                                                )
                                                                .truncate(),
                                                            );
                                                        }
                                                    });
                                                } else {
                                                    ui.horizontal_centered(|ui| {
                                                        ui.add(
                                                            egui::Label::new(text_dim(
                                                                &now_playing,
                                                                12.0,
                                                            ))
                                                            .truncate(),
                                                        );
                                                    });
                                                }
                                            },
                                        );

                                        // Actions: Test + Remove
                                        ui.allocate_new_ui(
                                            egui::UiBuilder::new()
                                                .max_rect(col_r(row_r, x_act, w_act)),
                                            |ui| {
                                                ui.with_layout(
                                                    Layout::right_to_left(Align::Center),
                                                    |ui| {
                                                        ui.spacing_mut().item_spacing.x = 6.0;
                                                        if small_ghost_btn(ui, "Remove").clicked() {
                                                            delete_id = Some(ch_id.clone());
                                                        }
                                                        if is_testing {
                                                            ui.label(text_dim("…", 12.0));
                                                        } else if small_soft_btn(ui, "Test")
                                                            .clicked()
                                                        {
                                                            test_channel_id = Some(ch_id.clone());
                                                        }
                                                    },
                                                );
                                            },
                                        );
                                    }
                                });
                            });
                        ui.add_space(16.0);
                    });
                }
            }

            // ===============================================================
            // SUB-TAB 3: SOURCE & EPG (Full M3U / Xtream / Direct editor right on Live TV!)
            // ===============================================================
            LiveTvSubTab::Source => {
                ScrollArea::vertical().show(ui, |ui| {
                    ui.set_max_width(820.0);
                    section_card(
                        ui,
                        "IPTV Playlist & XMLTV Guide Source",
                        Some("Configure where Nightfeed pulls IPTV channels and TV guide schedules. Streams always stay on your ISP connection, never the torrent VPN."),
                        Some((src_badge, if src_badge == "None" { "ignored" } else { "gold" })),
                        |ui| {
                            field_label(ui, "Source type");
                            ui.horizontal_wrapped(|ui| {
                                for (val, lbl) in [
                                    ("none", "None"),
                                    ("m3u", "M3U / M3U8 file or URL"),
                                    ("xtream", "Xtream Codes"),
                                    ("direct", "Direct stream URL"),
                                ] {
                                    if filter_pill(
                                        ui,
                                        self.data.settings.live_tv_source_type == val,
                                        lbl,
                                    )
                                    .clicked()
                                    {
                                        self.data.settings.live_tv_source_type = val.into();
                                        persist_needed = true;
                                    }
                                }
                            });
                            ui.add_space(10.0);

                            match self.data.settings.live_tv_source_type.as_str() {
                                "m3u" => {
                                    field_label(ui, "M3U URL or local file path");
                                    ui.horizontal(|ui| {
                                        let w = (ui.available_width() - 98.0).max(180.0);
                                        if ui
                                            .add(input_singleline(
                                                &mut self.data.settings.live_tv_m3u_url,
                                                "https://…/playlist.m3u or C:\\path\\playlist.m3u8",
                                                w,
                                            ))
                                            .changed()
                                        {
                                            self.settings_dirty = true;
                                        }
                                        if soft_btn(ui, "Browse…").clicked() {
                                            if let Some(p) = rfd::FileDialog::new()
                                                .add_filter("M3U Playlist", &["m3u", "m3u8", "txt"])
                                                .pick_file()
                                            {
                                                self.data.settings.live_tv_m3u_url =
                                                    p.to_string_lossy().to_string();
                                                persist_needed = true;
                                            }
                                        }
                                    });
                                    ui.add_space(8.0);
                                    field_label(ui, "XMLTV Guide URL (optional, supports .xml and .xml.gz)");
                                    if ui
                                        .add(input_singleline(
                                            &mut self.data.settings.live_tv_xmltv_url,
                                            "https://…/epg.xml.gz",
                                            f32::INFINITY,
                                        ))
                                        .changed()
                                    {
                                        self.settings_dirty = true;
                                    }
                                }
                                "xtream" => {
                                    ui.columns(2, |cols| {
                                        cols[0].vertical(|ui| {
                                            field_label(ui, "Xtream Host");
                                            if ui
                                                .add(input_singleline(
                                                    &mut self.data.settings.live_tv_xtream_host,
                                                    "http://provider.example:8080 or host",
                                                    f32::INFINITY,
                                                ))
                                                .changed()
                                            {
                                                self.settings_dirty = true;
                                            }
                                        });
                                        cols[1].vertical(|ui| {
                                            field_label(ui, "Port (when not in Host)");
                                            if num_edit_u16(
                                                ui,
                                                "ltv_xtream_port",
                                                &mut self.data.settings.live_tv_xtream_port,
                                                1,
                                                65535,
                                                120.0,
                                            ) {
                                                self.settings_dirty = true;
                                            }
                                        });
                                    });
                                    ui.add_space(8.0);
                                    ui.columns(2, |cols| {
                                        cols[0].vertical(|ui| {
                                            field_label(ui, "Username");
                                            if ui
                                                .add(input_singleline(
                                                    &mut self.data.settings.live_tv_xtream_username,
                                                    "Xtream username",
                                                    f32::INFINITY,
                                                ))
                                                .changed()
                                            {
                                                self.settings_dirty = true;
                                            }
                                        });
                                        cols[1].vertical(|ui| {
                                            field_label(ui, "Password (never logged)");
                                            if ui
                                                .add(
                                                    egui::TextEdit::singleline(
                                                        &mut self.data.settings.live_tv_xtream_password,
                                                    )
                                                    .password(true)
                                                    .margin(egui::Margin::symmetric(10.0, 7.0))
                                                    .desired_width(f32::INFINITY),
                                                )
                                                .changed()
                                            {
                                                self.settings_dirty = true;
                                            }
                                        });
                                    });
                                    ui.add_space(8.0);
                                    field_label(ui, "XMLTV Guide URL override (optional — leave blank for Xtream EPG)");
                                    if ui
                                        .add(input_singleline(
                                            &mut self.data.settings.live_tv_xmltv_url,
                                            "Optional custom .xml or .xml.gz URL",
                                            f32::INFINITY,
                                        ))
                                        .changed()
                                    {
                                        self.settings_dirty = true;
                                    }
                                    ui.add_space(10.0);
                                    if setting_toggle_row(
                                        ui,
                                        "Use HLS (.m3u8) instead of MPEG-TS",
                                        Some("Enable if your provider works more reliably over HLS; Nightfeed converts HLS to MPEG-TS for Plex automatically."),
                                        &mut self.data.settings.live_tv_xtream_hls,
                                    ) {
                                        persist_needed = true;
                                    }
                                }
                                "direct" => {
                                    field_label(ui, "Direct stream URL");
                                    if ui
                                        .add(input_singleline(
                                            &mut self.data.settings.live_tv_direct_url,
                                            "https://…/stream.m3u8 or .ts",
                                            f32::INFINITY,
                                        ))
                                        .changed()
                                    {
                                        self.settings_dirty = true;
                                    }
                                    ui.add_space(8.0);
                                    field_label(ui, "Channel name");
                                    if ui
                                        .add(input_singleline(
                                            &mut self.data.settings.live_tv_direct_name,
                                            "e.g. Live News HD",
                                            300.0,
                                        ))
                                        .changed()
                                    {
                                        self.settings_dirty = true;
                                    }
                                }
                                _ => {
                                    ui.label(text_dim(
                                        "Select M3U, Xtream Codes, or Direct stream above to import IPTV channels, or use Custom Library Channels to build 24/7 channels from your own shows & movies.",
                                        12.5,
                                    ));
                                }
                            }

                            ui.add_space(12.0);
                            divider(ui);
                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                if primary_btn(
                                    ui,
                                    if self.livetv_refreshing {
                                        "Refreshing…"
                                    } else {
                                        "Save & Refresh Playlist"
                                    },
                                )
                                .clicked()
                                    && !self.livetv_refreshing
                                {
                                    do_refresh = true;
                                }
                                if soft_btn(ui, "Save source").clicked() {
                                    persist_needed = true;
                                    self.settings_dirty = false;
                                    self.set_toast("Live TV source saved", false);
                                }
                            });
                        },
                    );
                });
            }
        }

        if let Some(cid) = pick_icon_for {
            if let Some(path) = rfd::FileDialog::new()
                .add_filter("Images", &["png", "jpg", "jpeg", "gif", "webp"])
                .pick_file()
            {
                match live_tv::save_channel_icon_file(&cid, &path) {
                    Ok(dest) => {
                        self.posters.invalidate(&dest);
                        if let Some(ch) = self.data.live_tv_lineup.iter_mut().find(|c| c.id == cid) {
                            ch.logo = dest;
                            ch.logo_custom = Some(true);
                        }
                        persist_needed = true;
                        self.set_toast("Channel icon updated", false);
                    }
                    Err(e) => self.set_toast(format!("Could not save icon: {}", e), true),
                }
            }
        }
        if let Some(did) = delete_id {
            self.data.live_tv_lineup.retain(|c| c.id != did);
            self.livetv_test_results.remove(&did);
            persist_needed = true;
        }
        if persist_needed {
            self.persist();
        }
        if do_refresh {
            let ctx = ui.ctx().clone();
            self.refresh_live_tv(&ctx);
        }
        if let Some(tid) = test_channel_id {
            let ctx = ui.ctx().clone();
            self.test_live_tv_channel(&ctx, tid);
        }
    }

    fn render_epg_picker_modal(&mut self, ctx: &egui::Context) {
        let Some(target_id) = self.livetv_epg_picker_for.clone() else {
            return;
        };
        let ch_name = self
            .data
            .live_tv_lineup
            .iter()
            .find(|c| c.id == target_id)
            .map(|c| c.name.clone())
            .unwrap_or_else(|| "Channel".into());

        let mut close = false;
        let mut chosen_epg: Option<String> = None;

        let screen = ctx.screen_rect();
        egui::Area::new(egui::Id::new("epg_modal_backdrop"))
            .fixed_pos(screen.min)
            .order(egui::Order::Middle)
            .show(ctx, |ui| {
                let (_, resp) = ui.allocate_exact_size(screen.size(), egui::Sense::click());
                ui.painter()
                    .rect_filled(screen, Rounding::ZERO, Color32::from_black_alpha(175));
                if resp.clicked() {
                    close = true;
                }
            });

        let modal_w = (screen.width() - 120.0).clamp(500.0, 680.0);
        egui::Window::new("Pick EPG Channel")
            .id(egui::Id::new("epg_picker_modal"))
            .title_bar(false)
            .resizable(false)
            .collapsible(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .fixed_size(Vec2::new(modal_w, 480.0))
            .order(egui::Order::Foreground)
            .frame(
                Frame::none()
                    .fill(BG_CARD)
                    .rounding(Rounding::same(12.0))
                    .stroke(Stroke::new(1.0_f32, BORDER_STRONG))
                    .shadow(Shadow {
                        offset: Vec2::new(0.0, 18.0),
                        blur: 40.0,
                        spread: 0.0,
                        color: Color32::from_black_alpha(190),
                    })
                    .inner_margin(0.0),
            )
            .show(ctx, |ui| {
                ui.set_width(modal_w);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    Frame::none()
                        .fill(BG_TABLE_HEAD)
                        .rounding(Rounding {
                            nw: 12.0,
                            ne: 12.0,
                            sw: 0.0,
                            se: 0.0,
                        })
                        .inner_margin(egui::Margin::symmetric(20.0, 14.0))
                        .show(ui, |ui| {
                            ui.set_width(modal_w - 40.0);
                            ui.horizontal(|ui| {
                                ui.label(text_bold(format!("Pick EPG ID — {}", ch_name), 15.5));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ghost_btn(ui, "✕ Close").clicked() {
                                        close = true;
                                    }
                                });
                            });
                        });
                    divider(ui);

                    Frame::none()
                        .inner_margin(egui::Margin::symmetric(20.0, 14.0))
                        .show(ui, |ui| {
                            ui.set_width(modal_w - 40.0);
                            ui.horizontal(|ui| {
                                ui.add(input_singleline(
                                    &mut self.livetv_epg_picker_query,
                                    "Filter loaded XMLTV guide channels…",
                                    (modal_w - 170.0).max(200.0),
                                ));
                                if soft_btn(ui, "Clear EPG ID").clicked() {
                                    chosen_epg = Some(String::new());
                                }
                            });
                            ui.add_space(10.0);

                            let options = self.live_tv.epg_options();
                            if options.is_empty() {
                                ui.add_space(24.0);
                                ui.vertical_centered(|ui| {
                                    ui.label(text_semibold("No XMLTV EPG channels loaded", 14.5));
                                    ui.add_space(4.0);
                                    ui.label(text_dim(
                                        "Add an XMLTV URL or Xtream source and click Refresh playlist & EPG.",
                                        12.5,
                                    ));
                                });
                            } else {
                                let q = self.livetv_epg_picker_query.trim().to_ascii_lowercase();
                                let matches: Vec<(String, String)> = options
                                    .into_iter()
                                    .filter(|(id, name)| {
                                        q.is_empty()
                                            || id.to_ascii_lowercase().contains(&q)
                                            || name.to_ascii_lowercase().contains(&q)
                                    })
                                    .take(200)
                                    .collect();
                                ui.label(text_muted(
                                    format!("Showing {} match(es) — click a channel to assign", matches.len()),
                                    11.5,
                                ));
                                ui.add_space(6.0);
                                divider(ui);
                                ScrollArea::vertical().max_height(330.0).show(ui, |ui| {
                                    let row_w = modal_w - 44.0;
                                    for (id, name) in matches {
                                        let (r, resp) = ui.allocate_exact_size(
                                            Vec2::new(row_w, 34.0),
                                            egui::Sense::click(),
                                        );
                                        if resp.hovered() {
                                            ui.painter().rect_filled(
                                                r,
                                                Rounding::same(6.0),
                                                BG_ROW_HOVER,
                                            );
                                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                        }
                                        ui.allocate_new_ui(
                                            egui::UiBuilder::new()
                                                .max_rect(r.shrink2(Vec2::new(8.0, 0.0))),
                                            |ui| {
                                                ui.horizontal_centered(|ui| {
                                                    ui.label(text_semibold(&name, 13.0));
                                                    ui.with_layout(
                                                        Layout::right_to_left(Align::Center),
                                                        |ui| {
                                                            ui.label(text_mono(&id, 11.5, TEXT_MUTED));
                                                        },
                                                    );
                                                });
                                            },
                                        );
                                        if resp.clicked() {
                                            chosen_epg = Some(id);
                                        }
                                        divider(ui);
                                    }
                                });
                            }
                        });
                });
            });

        if let Some(epg_id) = chosen_epg {
            if let Some(ch) = self
                .data
                .live_tv_lineup
                .iter_mut()
                .find(|c| c.id == target_id)
            {
                ch.tvg_id = epg_id;
                ch.epg_custom = Some(true);
            }
            self.persist();
            close = true;
        }
        if close {
            self.livetv_epg_picker_for = None;
            self.livetv_epg_picker_query.clear();
        }
    }

    fn render_addons(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(text_bold("Addons", 26.0));
                ui.label(text_dim(
                    format!(
                        "{} installed · shared with Electron (%APPDATA%\\Nightfeed\\addons)",
                        self.installed_addons.len()
                    ),
                    13.0,
                ));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if soft_btn(ui, "Open folder").clicked() {
                    let _ = std::fs::create_dir_all(addons::addons_dir());
                    let _ = open::that(addons::addons_dir());
                }
                if ui
                    .add_enabled(
                        !self.addon_catalog_loading,
                        egui::Button::new(
                            RichText::new(if self.addon_catalog_loading {
                                "Loading catalog…"
                            } else {
                                "Load official catalog"
                            })
                            .family(font_semibold())
                            .size(13.0),
                        ),
                    )
                    .clicked()
                {
                    self.addon_catalog_loading = true;
                    let tx = self.bg_tx.clone();
                    let c = ui.ctx().clone();
                    self.rt.spawn(async move {
                        let res = addons::fetch_catalog().await.map_err(|e| e.to_string());
                        let _ = tx.send(BgEvent::AddonCatalogLoaded(res));
                        c.request_repaint();
                    });
                }
                if soft_btn(ui, "Refresh").clicked() {
                    self.installed_addons = addons::list_installed_addons();
                    self.addon_settings_cache = addons::read_addon_settings();
                }
            });
        });
        ui.add_space(14.0);

        let mut toggle_action: Option<(String, bool)> = None;
        let mut save_addon_settings = false;

        ScrollArea::vertical().show(ui, |ui| {
            ui.label(
                RichText::new(format!("INSTALLED ADDONS ({})", self.installed_addons.len()))
                    .family(font_bold())
                    .size(11.5)
                    .color(GOLD),
            );
            ui.add_space(8.0);
            if self.installed_addons.is_empty() {
                card(ui, |ui| {
                    ui.label(text_dim(
                        "No addons installed in %APPDATA%\\Nightfeed\\addons.",
                        13.0,
                    ));
                });
            } else {
                let avail = ui.available_width();
                let cols = if avail >= 920.0 {
                    3
                } else if avail >= 580.0 {
                    2
                } else {
                    1
                };
                let addons_list = self.installed_addons.clone();
                for row in addons_list.chunks(cols) {
                    ui.columns(cols, |col_uis| {
                        for (idx, a) in row.iter().enumerate() {
                            let cu = &mut col_uis[idx];
                            let cw = cu.available_width();
                            Frame::none()
                                .fill(BG_CARD)
                                .rounding(Rounding::same(10.0))
                                .stroke(Stroke::new(1.0_f32, BORDER))
                                .inner_margin(egui::Margin::symmetric(18.0, 15.0))
                                .show(cu, |ui| {
                                    ui.set_width((cw - 36.0).max(120.0));
                                    ui.set_min_height(114.0);
                                    ui.vertical(|ui| {
                                        ui.horizontal(|ui| {
                                            let mut en = a.enabled;
                                            if ui.checkbox(&mut en, "").changed() {
                                                toggle_action = Some((a.id.clone(), en));
                                            }
                                            ui.label(text_semibold(&a.name, 15.0));
                                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                badge(
                                                    ui,
                                                    if a.enabled { "Enabled" } else { "Off" },
                                                    if a.enabled { "online" } else { "ignored" },
                                                );
                                            });
                                        });
                                        ui.label(text_muted(
                                            format!("v{} · {} · {}", a.version, a.author, a.source),
                                            11.5,
                                        ));
                                        if !a.description.is_empty() {
                                            ui.add_space(5.0);
                                            ui.label(text_dim(&a.description, 12.5));
                                        }
                                        if let Some(cfg) = self.addon_settings_cache.get_mut(&a.id) {
                                            if !cfg.is_empty() {
                                                ui.add_space(10.0);
                                                divider(ui);
                                                ui.add_space(8.0);
                                                let mut keys: Vec<String> = cfg.keys().cloned().collect();
                                                keys.sort();
                                                for k in keys {
                                                    if let Some(val) = cfg.get_mut(&k) {
                                                        field_label(ui, &humanize_addon_key(&k));
                                                        if ui
                                                            .add(
                                                                egui::TextEdit::singleline(val)
                                                                    .desired_width(f32::INFINITY),
                                                            )
                                                            .changed()
                                                        {
                                                            save_addon_settings = true;
                                                        }
                                                        ui.add_space(4.0);
                                                    }
                                                }
                                            }
                                        }
                                    });
                                });
                        }
                    });
                    ui.add_space(10.0);
                }
            }

            if !self.addon_catalog.is_empty() {
                ui.add_space(14.0);
                ui.label(
                    RichText::new(format!("OFFICIAL CATALOG ({})", self.addon_catalog.len()))
                        .family(font_bold())
                        .size(11.5)
                        .color(GOLD),
                );
                ui.add_space(8.0);
                for c in &self.addon_catalog {
                    card(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(text_semibold(&c.name, 14.5));
                            ui.label(text_muted(format!("v{} · {}", c.version, c.author), 12.0));
                        });
                        if !c.description.is_empty() {
                            ui.label(text_dim(&c.description, 12.5));
                        }
                    });
                    ui.add_space(6.0);
                }
            }
        });

        if let Some((id, en)) = toggle_action {
            if let Err(e) = addons::set_addon_enabled(&id, en) {
                self.set_toast(format!("Failed updating addon state: {}", e), true);
            } else {
                self.installed_addons = addons::list_installed_addons();
            }
        }
        if save_addon_settings {
            let _ = addons::write_addon_settings(&self.addon_settings_cache);
        }
    }

    fn render_settings(&mut self, ui: &mut Ui) {
        let vpn_st = self.vpn.status();
        let mcp_st = self.mcp.status();
        let ltv_st = self.live_tv.status();
        let tg_st = self.telegram.status();
        let portal_st = self.web_portal.status();

        // Top Settings Header + Sticky Save Bar
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(text_bold("Settings", 26.0));
                ui.label(text_dim(
                    "Shared directly with Stable (Electron) — changes apply immediately after Save",
                    12.5,
                ));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if primary_btn(
                    ui,
                    if self.settings_dirty {
                        "Save changes"
                    } else {
                        "Save settings"
                    },
                )
                .clicked()
                {
                    let ctx = ui.ctx().clone();
                    let startup = self.data.settings.launch_on_startup;
                    let watchdog = self.data.settings.restart_on_crash;
                    self.rt.spawn_blocking(move || {
                        sys_win::sync_launch_on_startup(startup);
                        sys_win::sync_crash_watchdog(watchdog);
                    });
                    self.persist();
                    self.settings_dirty = false;
                    self.start_local_disk_scan(&ctx, false);
                    self.set_toast("Settings saved (shared with Electron)", false);
                }
                if self.settings_dirty {
                    ui.add_space(6.0);
                    badge(ui, "Unsaved changes", "gold");
                }
            });
        });
        ui.add_space(14.0);

        let mut do_check_updates = false;
        let mut do_download_update = false;
        let mut do_install_update: Option<PathBuf> = None;
        let mut do_check_ovpn = false;
        let mut do_redetect_ovpn = false;
        let mut do_download_ovpn = false;
        let mut do_install_ovpn: Option<PathBuf> = None;
        let mut do_import_ovpn = false;
        let mut do_connect_ovpn = false;
        let mut do_disconnect_ovpn = false;
        let mut do_test_tg = false;
        let mut do_test_ftp = false;
        let mut do_set_portal_pw = false;
        let mut do_regen_mcp = false;
        let mut do_copy_mcp = false;
        let mut do_export_backup = false;
        let mut do_pick_import_backup = false;
        let mut do_confirm_import_backup = false;

        let vpn_dot = match vpn_st.state {
            VpnConnectionState::Connected => Some(OK_GREEN),
            VpnConnectionState::Connecting => Some(GOLD),
            VpnConnectionState::Error => Some(WARN_RED),
            VpnConnectionState::Disconnected => vpn_st.kill_switch.then_some(WARN_RED),
        };
        let ltv_dot = if ltv_st.listening {
            Some(OK_GREEN)
        } else if ltv_st.enabled {
            Some(WARN_RED)
        } else {
            None
        };
        let tg_dot = if tg_st.polling {
            Some(OK_GREEN)
        } else if tg_st.enabled {
            Some(WARN_RED)
        } else {
            None
        };
        let portal_dot = if portal_st.listening {
            Some(OK_GREEN)
        } else if portal_st.enabled {
            Some(WARN_RED)
        } else {
            None
        };
        let ftp_dot = self.data.settings.ftp_enabled.then_some(OK_GREEN);
        let mcp_dot = if mcp_st.running {
            Some(OK_GREEN)
        } else if mcp_st.enabled {
            Some(WARN_RED)
        } else {
            None
        };
        let upd_dot = (self.update_available.is_some() || self.ovpn_available.is_some()).then_some(GOLD);

        let avail_w = ui.available_width();
        let avail_h = ui.available_height();
        let nav_w = 204.0_f32;
        let gap = 18.0_f32;
        let pane_w = (avail_w - nav_w - gap - 2.0).max(340.0);

        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;

            // Left Category Navigation Rail
            Frame::none()
                .fill(BG_CARD)
                .rounding(Rounding::same(11.0))
                .stroke(Stroke::new(1.0_f32, BORDER))
                .inner_margin(egui::Margin::symmetric(10.0, 12.0))
                .show(ui, |ui| {
                    ui.set_width(nav_w - 20.0);
                    ui.set_min_height((avail_h - 32.0).max(360.0));
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;

                        let groups: [(&str, &[(SettingsSection, &str, Option<Color32>)]); 3] = [
                            (
                                "CORE",
                                &[
                                    (SettingsSection::Library, "Library Folders", None),
                                    (SettingsSection::Quality, "Quality & Filters", None),
                                    (SettingsSection::Downloads, "Downloads & Auto", None),
                                    (SettingsSection::Indexers, "Torrent Indexers", None),
                                ],
                            ),
                            (
                                "SERVICES",
                                &[
                                    (SettingsSection::Vpn, "VPN (OpenVPN)", vpn_dot),
                                    (SettingsSection::LiveTv, "Live TV (Plex)", ltv_dot),
                                    (SettingsSection::Telegram, "Telegram Bot", tg_dot),
                                    (SettingsSection::WebPortal, "Web Portal", portal_dot),
                                    (SettingsSection::Ftp, "FTP Auto-Upload", ftp_dot),
                                    (SettingsSection::Mcp, "AI Agents (MCP)", mcp_dot),
                                ],
                            ),
                            (
                                "SYSTEM",
                                &[(
                                    SettingsSection::UpdatesBackup,
                                    "Updates & Backup",
                                    upd_dot,
                                )],
                            ),
                        ];

                        for (g_idx, (g_name, items)) in groups.iter().enumerate() {
                            if g_idx > 0 {
                                ui.add_space(10.0);
                            }
                            ui.horizontal(|ui| {
                                ui.add_space(10.0);
                                ui.label(
                                    RichText::new(*g_name)
                                        .family(font_semibold())
                                        .size(9.5)
                                        .color(Color32::from_rgb(86, 85, 81)),
                                );
                            });
                            ui.add_space(3.0);
                            for &(sec, lbl, dot) in *items {
                                if settings_nav_item(ui, self.settings_section == sec, lbl, dot)
                                    .clicked()
                                {
                                    self.settings_section = sec;
                                }
                            }
                        }
                    });
                });

            // Right Focused Category Workspace
            ui.allocate_ui(Vec2::new(pane_w, avail_h), |ui| {
                ScrollArea::vertical()
                    .id_salt("settings_pane_scroll")
                    .show(ui, |ui| {
                        let content_w = (pane_w - 14.0).min(820.0);
                        ui.set_width(content_w);
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 14.0;

                            match self.settings_section {
                                // ---------------------------------------------------
                                // 1. LIBRARY FOLDERS (Multi-root TV & Movies + Staging)
                                // ---------------------------------------------------
                                SettingsSection::Library => {
                                    section_card(
                                        ui,
                                        "TV Library Roots",
                                        Some("New shows and new seasons save to the top (Default) library. Existing seasons on other libraries are reused unless that drive drops below the free space limit below."),
                                        None,
                                        |ui| {
                                            if self.data.settings.library_roots.is_empty()
                                                && !self.data.settings.library_root.is_empty()
                                            {
                                                self.data
                                                    .settings
                                                    .library_roots
                                                    .push(self.data.settings.library_root.clone());
                                            }
                                            let mut swap: Option<(usize, usize)> = None;
                                            let mut remove_idx: Option<usize> = None;
                                            let len = self.data.settings.library_roots.len();
                                            for i in 0..len {
                                                let row_avail = ui.available_width();
                                                ui.horizontal(|ui| {
                                                    if i == 0 {
                                                        badge(ui, "Default", "gold");
                                                    } else {
                                                        ui.add_space(60.0);
                                                    }
                                                    let input_w = (row_avail - 266.0).max(140.0);
                                                    if ui
                                                        .add(input_singleline(
                                                            &mut self.data.settings.library_roots[i],
                                                            "E:\\TV-Shows",
                                                            input_w,
                                                        ))
                                                        .changed()
                                                    {
                                                        if i == 0 {
                                                            self.data.settings.library_root =
                                                                self.data.settings.library_roots[0]
                                                                    .clone();
                                                        }
                                                        self.settings_dirty = true;
                                                    }
                                                    if ui
                                                        .add_enabled(i > 0, egui::Button::new("↑").rounding(Rounding::same(6.0)))
                                                        .on_hover_text("Move up")
                                                        .clicked()
                                                    {
                                                        swap = Some((i, i - 1));
                                                    }
                                                    if ui
                                                        .add_enabled(i + 1 < len, egui::Button::new("↓").rounding(Rounding::same(6.0)))
                                                        .on_hover_text("Move down")
                                                        .clicked()
                                                    {
                                                        swap = Some((i, i + 1));
                                                    }
                                                    if small_ghost_btn(ui, "Remove").clicked() {
                                                        remove_idx = Some(i);
                                                    }
                                                });
                                            }
                                            if let Some((a, b)) = swap {
                                                self.data.settings.library_roots.swap(a, b);
                                                self.data.settings.library_root = self
                                                    .data
                                                    .settings
                                                    .library_roots
                                                    .first()
                                                    .cloned()
                                                    .unwrap_or_default();
                                                self.settings_dirty = true;
                                            }
                                            if let Some(rm) = remove_idx {
                                                self.data.settings.library_roots.remove(rm);
                                                self.data.settings.library_root = self
                                                    .data
                                                    .settings
                                                    .library_roots
                                                    .first()
                                                    .cloned()
                                                    .unwrap_or_default();
                                                self.settings_dirty = true;
                                            }
                                            ui.add_space(4.0);
                                            if soft_btn(ui, "+ Add TV folder…").clicked() {
                                                if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                                                    let p = dir.to_string_lossy().to_string();
                                                    if !self
                                                        .data
                                                        .settings
                                                        .library_roots
                                                        .iter()
                                                        .any(|r| r.eq_ignore_ascii_case(&p))
                                                    {
                                                        self.data.settings.library_roots.push(p);
                                                        self.data.settings.library_root = self
                                                            .data
                                                            .settings
                                                            .library_roots
                                                            .first()
                                                            .cloned()
                                                            .unwrap_or_default();
                                                        self.settings_dirty = true;
                                                    }
                                                }
                                            }
                                            ui.add_space(6.0);
                                            if soft_btn(ui, "Scan folders & import…").clicked() {
                                                self.open_folder_scan_modal(ScanScope::Both);
                                            }
                                        },
                                    );

                                    section_card(
                                        ui,
                                        "Movie Library Roots",
                                        Some("The top folder is used for new movies. Existing '{Title} ({Year})' folders in any listed library are reused."),
                                        None,
                                        |ui| {
                                            if self.data.settings.movie_library_roots.is_empty()
                                                && !self.data.settings.movie_library_root.is_empty()
                                            {
                                                self.data.settings.movie_library_roots.push(
                                                    self.data.settings.movie_library_root.clone(),
                                                );
                                            }
                                            let mut swap: Option<(usize, usize)> = None;
                                            let mut remove_idx: Option<usize> = None;
                                            let len = self.data.settings.movie_library_roots.len();
                                            for i in 0..len {
                                                let row_avail = ui.available_width();
                                                ui.horizontal(|ui| {
                                                    if i == 0 {
                                                        badge(ui, "Default", "gold");
                                                    } else {
                                                        ui.add_space(60.0);
                                                    }
                                                    let input_w = (row_avail - 266.0).max(140.0);
                                                    if ui
                                                        .add(input_singleline(
                                                            &mut self.data.settings.movie_library_roots[i],
                                                            "E:\\Movies",
                                                            input_w,
                                                        ))
                                                        .changed()
                                                    {
                                                        if i == 0 {
                                                            self.data.settings.movie_library_root =
                                                                self.data
                                                                    .settings
                                                                    .movie_library_roots[0]
                                                                    .clone();
                                                        }
                                                        self.settings_dirty = true;
                                                    }
                                                    if ui
                                                        .add_enabled(i > 0, egui::Button::new("↑").rounding(Rounding::same(6.0)))
                                                        .on_hover_text("Move up")
                                                        .clicked()
                                                    {
                                                        swap = Some((i, i - 1));
                                                    }
                                                    if ui
                                                        .add_enabled(i + 1 < len, egui::Button::new("↓").rounding(Rounding::same(6.0)))
                                                        .on_hover_text("Move down")
                                                        .clicked()
                                                    {
                                                        swap = Some((i, i + 1));
                                                    }
                                                    if small_ghost_btn(ui, "Remove").clicked() {
                                                        remove_idx = Some(i);
                                                    }
                                                });
                                            }
                                            if let Some((a, b)) = swap {
                                                self.data.settings.movie_library_roots.swap(a, b);
                                                self.data.settings.movie_library_root = self
                                                    .data
                                                    .settings
                                                    .movie_library_roots
                                                    .first()
                                                    .cloned()
                                                    .unwrap_or_default();
                                                self.settings_dirty = true;
                                            }
                                            if let Some(rm) = remove_idx {
                                                self.data.settings.movie_library_roots.remove(rm);
                                                self.data.settings.movie_library_root = self
                                                    .data
                                                    .settings
                                                    .movie_library_roots
                                                    .first()
                                                    .cloned()
                                                    .unwrap_or_default();
                                                self.settings_dirty = true;
                                            }
                                            ui.add_space(4.0);
                                            if soft_btn(ui, "+ Add Movie folder…").clicked() {
                                                if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                                                    let p = dir.to_string_lossy().to_string();
                                                    if !self
                                                        .data
                                                        .settings
                                                        .movie_library_roots
                                                        .iter()
                                                        .any(|r| r.eq_ignore_ascii_case(&p))
                                                    {
                                                        self.data
                                                            .settings
                                                            .movie_library_roots
                                                            .push(p);
                                                        self.data.settings.movie_library_root = self
                                                            .data
                                                            .settings
                                                            .movie_library_roots
                                                            .first()
                                                            .cloned()
                                                            .unwrap_or_default();
                                                        self.settings_dirty = true;
                                                    }
                                                }
                                            }
                                        },
                                    );

                                    section_card(
                                        ui,
                                        "Low Free Space Safeguard",
                                        Some("When a secondary library drive holding an existing season or movie drops below this free space threshold, new downloads automatically save to the top (Default) library instead."),
                                        None,
                                        |ui| {
                                            setting_row(
                                                ui,
                                                "Minimum free disk space (GB)",
                                                Some("Default 30 GB. Set to 0 to disable the free space check."),
                                                |ui| {
                                                    ui.horizontal(|ui| {
                                                        if num_edit_u64(
                                                            ui,
                                                            "settings_min_free_space_gb",
                                                            &mut self.data.settings.min_free_space_gb,
                                                            0,
                                                            10_000,
                                                            96.0,
                                                        ) {
                                                            self.settings_dirty = true;
                                                        }
                                                        ui.label(text_dim("GB", 12.5));
                                                    });
                                                },
                                            );
                                        },
                                    );

                                    section_card(
                                        ui,
                                        "Process / Staging Folder (Optional)",
                                        Some("Download here first, verify resolution and minimum size, rename, then move cleanly into your library."),
                                        None,
                                        |ui| {
                                            ui.horizontal(|ui| {
                                                let w = (ui.available_width() - 216.0).max(160.0);
                                                if ui
                                                    .add(input_singleline(
                                                        &mut self.data.settings.process_folder,
                                                        "Leave blank to download straight into the library",
                                                        w,
                                                    ))
                                                    .changed()
                                                {
                                                    self.settings_dirty = true;
                                                }
                                                if soft_btn(ui, "Browse…").clicked() {
                                                    if let Some(dir) =
                                                        rfd::FileDialog::new().pick_folder()
                                                    {
                                                        self.data.settings.process_folder =
                                                            dir.to_string_lossy().to_string();
                                                        self.settings_dirty = true;
                                                    }
                                                }
                                                if soft_btn(ui, "Clean now")
                                                    .on_hover_text("Remove orphaned nf-* staging folders not used by any active download")
                                                    .clicked()
                                                {
                                                    let ctx = ui.ctx().clone();
                                                    self.trigger_staging_cleanup(&ctx, false);
                                                }
                                            });
                                        },
                                    );
                                }

                                // ---------------------------------------------------
                                // 2. QUALITY & FILTERS
                                // ---------------------------------------------------
                                SettingsSection::Quality => {
                                    section_card(
                                        ui,
                                        "Resolution Targets",
                                        Some("Preferred resolution is picked first; Nightfeed never auto-keeps a release below the minimum resolution."),
                                        None,
                                        |ui| {
                                            ui.columns(2, |cols| {
                                                cols[0].vertical(|ui| {
                                                    field_label(ui, "TV Preferred Resolution");
                                                    let prev = self.data.settings.default_resolution.clone();
                                                    egui::ComboBox::from_id_salt("tv_pref")
                                                        .width(180.0)
                                                        .selected_text(&self.data.settings.default_resolution)
                                                        .show_ui(ui, |ui| {
                                                            for r in ["720p", "1080p", "2160p"] {
                                                                ui.selectable_value(&mut self.data.settings.default_resolution, r.into(), r);
                                                            }
                                                        });
                                                    if self.data.settings.default_resolution != prev {
                                                        self.settings_dirty = true;
                                                    }
                                                    ui.add_space(10.0);
                                                    field_label(ui, "TV Minimum Resolution");
                                                    let prev_min = self.data.settings.minimum_resolution.clone();
                                                    egui::ComboBox::from_id_salt("tv_min")
                                                        .width(180.0)
                                                        .selected_text(&self.data.settings.minimum_resolution)
                                                        .show_ui(ui, |ui| {
                                                            for r in ["720p", "1080p", "2160p"] {
                                                                ui.selectable_value(&mut self.data.settings.minimum_resolution, r.into(), r);
                                                            }
                                                        });
                                                    if self.data.settings.minimum_resolution != prev_min {
                                                        self.settings_dirty = true;
                                                    }
                                                });
                                                cols[1].vertical(|ui| {
                                                    field_label(ui, "Movie Preferred Resolution");
                                                    let prev_m = self.data.settings.default_movie_resolution.clone();
                                                    egui::ComboBox::from_id_salt("mov_pref")
                                                        .width(180.0)
                                                        .selected_text(&self.data.settings.default_movie_resolution)
                                                        .show_ui(ui, |ui| {
                                                            for r in ["720p", "1080p", "2160p"] {
                                                                ui.selectable_value(&mut self.data.settings.default_movie_resolution, r.into(), r);
                                                            }
                                                        });
                                                    if self.data.settings.default_movie_resolution != prev_m {
                                                        self.settings_dirty = true;
                                                    }
                                                    ui.add_space(10.0);
                                                    field_label(ui, "Movie Minimum Resolution");
                                                    let prev_mm = self.data.settings.minimum_movie_resolution.clone();
                                                    egui::ComboBox::from_id_salt("mov_min")
                                                        .width(180.0)
                                                        .selected_text(&self.data.settings.minimum_movie_resolution)
                                                        .show_ui(ui, |ui| {
                                                            for r in ["720p", "1080p", "2160p"] {
                                                                ui.selectable_value(&mut self.data.settings.minimum_movie_resolution, r.into(), r);
                                                            }
                                                        });
                                                    if self.data.settings.minimum_movie_resolution != prev_mm {
                                                        self.settings_dirty = true;
                                                    }
                                                });
                                            });
                                        },
                                    );

                                    section_card(
                                        ui,
                                        "Minimum File Sizes & Seeders",
                                        Some("Checked BEFORE downloading (at 0% torrent metadata) and verified after completion. Set 0 to disable a floor."),
                                        None,
                                        |ui| {
                                            field_label(ui, "TV Shows Minimum Size (MB)");
                                            ui.columns(3, |cols| {
                                                cols[0].horizontal(|ui| {
                                                    ui.label(text_dim("720p", 12.5));
                                                    if num_edit_u64(ui, "tv_mb_720", &mut self.data.settings.min_size_mb_tv_720p, 0, 100_000, 84.0) {
                                                        self.settings_dirty = true;
                                                    }
                                                    ui.label(text_muted("MB", 11.5));
                                                });
                                                cols[1].horizontal(|ui| {
                                                    ui.label(text_dim("1080p", 12.5));
                                                    if num_edit_u64(ui, "tv_mb_1080", &mut self.data.settings.min_size_mb_tv_1080p, 0, 100_000, 84.0) {
                                                        self.settings_dirty = true;
                                                    }
                                                    ui.label(text_muted("MB", 11.5));
                                                });
                                                cols[2].horizontal(|ui| {
                                                    ui.label(text_dim("2160p", 12.5));
                                                    if num_edit_u64(ui, "tv_mb_2160", &mut self.data.settings.min_size_mb_tv_2160p, 0, 200_000, 84.0) {
                                                        self.settings_dirty = true;
                                                    }
                                                    ui.label(text_muted("MB", 11.5));
                                                });
                                            });
                                            ui.add_space(10.0);
                                            field_label(ui, "Movies Minimum Size (MB)");
                                            ui.columns(3, |cols| {
                                                cols[0].horizontal(|ui| {
                                                    ui.label(text_dim("720p", 12.5));
                                                    if num_edit_u64(ui, "mov_mb_720", &mut self.data.settings.min_size_mb_movie_720p, 0, 100_000, 84.0) {
                                                        self.settings_dirty = true;
                                                    }
                                                    ui.label(text_muted("MB", 11.5));
                                                });
                                                cols[1].horizontal(|ui| {
                                                    ui.label(text_dim("1080p", 12.5));
                                                    if num_edit_u64(ui, "mov_mb_1080", &mut self.data.settings.min_size_mb_movie_1080p, 0, 100_000, 84.0) {
                                                        self.settings_dirty = true;
                                                    }
                                                    ui.label(text_muted("MB", 11.5));
                                                });
                                                cols[2].horizontal(|ui| {
                                                    ui.label(text_dim("2160p", 12.5));
                                                    if num_edit_u64(ui, "mov_mb_2160", &mut self.data.settings.min_size_mb_movie_2160p, 0, 200_000, 84.0) {
                                                        self.settings_dirty = true;
                                                    }
                                                    ui.label(text_muted("MB", 11.5));
                                                });
                                            });
                                            ui.add_space(10.0);
                                            divider(ui);
                                            ui.add_space(6.0);
                                            setting_row(
                                                ui,
                                                "Minimum seeders",
                                                Some("Auto-hunt skips torrents with fewer seeders than this threshold (default 8)."),
                                                |ui| {
                                                    if num_edit_u64(ui, "min_seeders", &mut self.data.settings.min_seeders, 0, 500, 84.0) {
                                                        self.settings_dirty = true;
                                                    }
                                                },
                                            );
                                        },
                                    );

                                    section_card(
                                        ui,
                                        "Release Blocklists",
                                        Some("One word or phrase per line. Any matching torrent is hidden from search results and skipped during auto-hunt."),
                                        None,
                                        |ui| {
                                            ui.columns(2, |cols| {
                                                cols[0].vertical(|ui| {
                                                    field_label(ui, "Remove from TV results");
                                                    if ui
                                                        .add(
                                                            egui::TextEdit::multiline(&mut self.data.settings.torrent_block_tv)
                                                                .desired_rows(5)
                                                                .margin(egui::Margin::symmetric(10.0, 8.0))
                                                                .desired_width(f32::INFINITY)
                                                                .hint_text("SYNCOPY\npre\nmulti\nAudio Description"),
                                                        )
                                                        .changed()
                                                    {
                                                        self.settings_dirty = true;
                                                    }
                                                });
                                                cols[1].vertical(|ui| {
                                                    field_label(ui, "Remove from Movie results");
                                                    if ui
                                                        .add(
                                                            egui::TextEdit::multiline(&mut self.data.settings.torrent_block_movies)
                                                                .desired_rows(5)
                                                                .margin(egui::Margin::symmetric(10.0, 8.0))
                                                                .desired_width(f32::INFINITY)
                                                                .hint_text("cam\ncamrip\nlatino\npre\nmulti"),
                                                        )
                                                        .changed()
                                                    {
                                                        self.settings_dirty = true;
                                                    }
                                                });
                                            });
                                        },
                                    );
                                }

                                // ---------------------------------------------------
                                // 3. DOWNLOADS, AUTO-HUNT & STARTUP
                                // ---------------------------------------------------
                                SettingsSection::Downloads => {
                                    section_card(
                                        ui,
                                        "Episode Checks & Auto-Download",
                                        Some("Controls how Nightfeed periodically checks for newly aired episodes and hunts missing or upgradeable releases."),
                                        None,
                                        |ui| {
                                            if setting_toggle_row(
                                                ui,
                                                "Auto-download new & missing episodes",
                                                Some("Automatically searches preferred resolution and queues healthy releases after refreshes."),
                                                &mut self.data.settings.auto_download_enabled,
                                            ) {
                                                self.settings_dirty = true;
                                            }
                                            ui.add_space(6.0);
                                            if setting_toggle_row(
                                                ui,
                                                "Auto-upgrade lower-resolution downloads",
                                                Some("Off by default. When enabled, Auto-Hunt also replaces already-downloaded 720p/1080p files below your preferred resolution (never touches Ignored episodes)."),
                                                &mut self.data.settings.auto_upgrade_enabled,
                                            ) {
                                                self.settings_dirty = true;
                                            }
                                            ui.add_space(6.0);
                                            divider(ui);
                                            ui.add_space(6.0);
                                            setting_row(
                                                ui,
                                                "Episode check interval (minutes)",
                                                Some("Set 0 to disable automatic background checks (manual Refresh always works)."),
                                                |ui| {
                                                    if num_edit_u64(ui, "refresh_int", &mut self.data.settings.refresh_interval_minutes, 0, 1440, 90.0) {
                                                        self.settings_dirty = true;
                                                    }
                                                },
                                            );
                                            ui.add_space(6.0);
                                            setting_row(
                                                ui,
                                                "Delay between auto-downloads (minutes)",
                                                Some("Optional pause between starting each queued episode (0 = minimal delay)."),
                                                |ui| {
                                                    if num_edit_u64(ui, "auto_dl_delay", &mut self.data.settings.auto_download_delay_minutes, 0, 120, 90.0) {
                                                        self.settings_dirty = true;
                                                    }
                                                },
                                            );
                                        },
                                    );

                                    section_card(
                                        ui,
                                        "Torrent Engine Limits (Native Rust librqbit)",
                                        Some("Connection limits and bandwidth caps for built-in BitTorrent downloads."),
                                        None,
                                        |ui| {
                                            setting_row(
                                                ui,
                                                "Max peer connections",
                                                Some("Maximum simultaneous peer connections per session (default 55–80)."),
                                                |ui| {
                                                    if num_edit_u64(ui, "max_conn", &mut self.data.settings.max_connections, 10, 500, 90.0) {
                                                        self.settings_dirty = true;
                                                    }
                                                },
                                            );
                                            ui.add_space(6.0);
                                            setting_row(
                                                ui,
                                                "Max download speed (KiB/s)",
                                                Some("0 = unlimited."),
                                                |ui| {
                                                    if num_edit_u64(ui, "dl_cap", &mut self.data.settings.max_download_speed_kbps, 0, 1_000_000, 90.0) {
                                                        self.settings_dirty = true;
                                                    }
                                                },
                                            );
                                            ui.add_space(6.0);
                                            setting_row(
                                                ui,
                                                "Max upload speed (KiB/s)",
                                                Some("0 = unlimited."),
                                                |ui| {
                                                    if num_edit_u64(ui, "ul_cap", &mut self.data.settings.max_upload_speed_kbps, 0, 1_000_000, 90.0) {
                                                        self.settings_dirty = true;
                                                    }
                                                },
                                            );
                                        },
                                    );

                                    section_card(
                                        ui,
                                        "Windows Startup & Recovery",
                                        Some("Preferences shared with the Electron Stable build."),
                                        None,
                                        |ui| {
                                            if setting_toggle_row(
                                                ui,
                                                "Launch on Windows startup",
                                                Some("Start Nightfeed automatically when you sign into Windows."),
                                                &mut self.data.settings.launch_on_startup,
                                            ) {
                                                self.settings_dirty = true;
                                            }
                                            ui.add_space(6.0);
                                            if setting_toggle_row(
                                                ui,
                                                "Restart Nightfeed if it crashes",
                                                Some("Keeps the Windows Task Scheduler watchdog setting synced with Electron."),
                                                &mut self.data.settings.restart_on_crash,
                                            ) {
                                                self.settings_dirty = true;
                                            }
                                        },
                                    );
                                }

                                // ---------------------------------------------------
                                // 4. TORRENT INDEXERS (All 24 Electron General + Anime cards!)
                                // ---------------------------------------------------
                                SettingsSection::Indexers => {
                                    let enabled_cnt = {
                                        let src = &self.data.settings.torrent_sources;
                                        [
                                            src.apibay, src.knaben, src.yourbittorrent, src.torrentfunk,
                                            src.torrentz, src.torrentscsv, src.eztv, src.yts,
                                            src.therarbg, src.torrentdownloads, src.solidtorrents,
                                            src.torrentdownload, src.tpbmirror, src.limetorrents,
                                            src.jackett, src.nyaa, src.tokyotosho, src.animetosho,
                                            src.bangumi, src.mikan, src.dmhy, src.acgnx,
                                            src.subsplease, src.sukebei,
                                        ]
                                        .into_iter()
                                        .filter(|b| *b)
                                        .count()
                                    };
                                    let cnt_lbl = format!("{} enabled", enabled_cnt);

                                    section_card(
                                        ui,
                                        "General Torrent Indexers",
                                        Some("Queried in parallel, merged by infohash, and ranked by preferred resolution first, then seeders."),
                                        Some((&cnt_lbl, "gold")),
                                        |ui| {
                                            let gen_rows: [(&str, &str, bool); 15] = {
                                                let src = &self.data.settings.torrent_sources;
                                                [
                                                    ("Apibay", "Pirate Bay JSON API", src.apibay),
                                                    ("Knaben", "Meta-search JSON API", src.knaben),
                                                    ("YourBittorrent", "Public search JSON", src.yourbittorrent),
                                                    ("TorrentFunk", "Public search JSON", src.torrentfunk),
                                                    ("Torrentz", "Search RSS with info hashes", src.torrentz),
                                                    ("Torrents.csv", "Open dump search API", src.torrentscsv),
                                                    ("EZTV", "TV releases via IMDb ID", src.eztv),
                                                    ("YTS", "YIFY Movies JSON API", src.yts),
                                                    ("TheRarBG", "Public JSON + TGX mirrors", src.therarbg),
                                                    ("TorrentDownloads", "Public search RSS", src.torrentdownloads),
                                                    ("SolidTorrents", "BitSearch JSON API", src.solidtorrents),
                                                    ("TorrentDownload.info", "Public search RSS", src.torrentdownload),
                                                    ("TPB Mirror", "Pirate Bay HTML mirrors", src.tpbmirror),
                                                    ("LimeTorrents", "Public RSS + magnets", src.limetorrents),
                                                    ("Jackett", "Self-hosted Torznab (optional)", src.jackett),
                                                ]
                                            };
                                            let mut toggled: Option<usize> = None;
                                            for pair in (0..gen_rows.len()).step_by(2) {
                                                ui.columns(2, |cols| {
                                                    let (l0, h0, mut v0) = gen_rows[pair];
                                                    if indexer_card(&mut cols[0], &mut v0, l0, h0) {
                                                        toggled = Some(pair);
                                                    }
                                                    if pair + 1 < gen_rows.len() {
                                                        let (l1, h1, mut v1) = gen_rows[pair + 1];
                                                        if indexer_card(&mut cols[1], &mut v1, l1, h1) {
                                                            toggled = Some(pair + 1);
                                                        }
                                                    }
                                                });
                                                ui.add_space(4.0);
                                            }
                                            if let Some(idx) = toggled {
                                                let s = &mut self.data.settings.torrent_sources;
                                                match idx {
                                                    0 => s.apibay = !s.apibay,
                                                    1 => s.knaben = !s.knaben,
                                                    2 => s.yourbittorrent = !s.yourbittorrent,
                                                    3 => s.torrentfunk = !s.torrentfunk,
                                                    4 => s.torrentz = !s.torrentz,
                                                    5 => s.torrentscsv = !s.torrentscsv,
                                                    6 => s.eztv = !s.eztv,
                                                    7 => s.yts = !s.yts,
                                                    8 => s.therarbg = !s.therarbg,
                                                    9 => s.torrentdownloads = !s.torrentdownloads,
                                                    10 => s.solidtorrents = !s.solidtorrents,
                                                    11 => s.torrentdownload = !s.torrentdownload,
                                                    12 => s.tpbmirror = !s.tpbmirror,
                                                    13 => s.limetorrents = !s.limetorrents,
                                                    14 => s.jackett = !s.jackett,
                                                    _ => {}
                                                }
                                                self.settings_dirty = true;
                                            }

                                            if self.data.settings.torrent_sources.jackett {
                                                ui.add_space(8.0);
                                                divider(ui);
                                                ui.add_space(8.0);
                                                ui.columns(2, |cols| {
                                                    cols[0].vertical(|ui| {
                                                        field_label(ui, "Jackett URL");
                                                        if ui
                                                            .add(input_singleline(
                                                                &mut self.data.settings.jackett_url,
                                                                "http://127.0.0.1:9117",
                                                                f32::INFINITY,
                                                            ))
                                                            .changed()
                                                        {
                                                            self.settings_dirty = true;
                                                        }
                                                    });
                                                    cols[1].vertical(|ui| {
                                                        field_label(ui, "Jackett API Key");
                                                        if ui
                                                            .add(
                                                                egui::TextEdit::singleline(
                                                                    &mut self.data.settings.jackett_api_key,
                                                                )
                                                                .password(true)
                                                                .margin(egui::Margin::symmetric(10.0, 7.0))
                                                                .desired_width(f32::INFINITY),
                                                            )
                                                            .changed()
                                                        {
                                                            self.settings_dirty = true;
                                                        }
                                                    });
                                                });
                                            }
                                        },
                                    );

                                    section_card(
                                        ui,
                                        "Anime Torrent Indexers",
                                        Some("Optional anime-focused sources searched in parallel when enabled."),
                                        None,
                                        |ui| {
                                            let s = &self.data.settings.torrent_sources;
                                            let anime_rows: [(&str, &str, bool); 9] = [
                                                ("Nyaa", "Anime / raw RSS", s.nyaa),
                                                ("Tokyo Toshokan", "Anime RSS + magnets", s.tokyotosho),
                                                ("AnimeTosho", "Anime JSON feed", s.animetosho),
                                                ("Bangumi.moe", "Anime JSON", s.bangumi),
                                                ("Mikan", "Anime RSS", s.mikan),
                                                ("DMHY", "Anime RSS", s.dmhy),
                                                ("ACGNX", "Anime RSS", s.acgnx),
                                                ("SubsPlease", "Anime JSON", s.subsplease),
                                                ("Sukebei", "Nyaa NSFW", s.sukebei),
                                            ];
                                            let mut toggled: Option<usize> = None;
                                            for pair in (0..anime_rows.len()).step_by(2) {
                                                ui.columns(2, |cols| {
                                                    let (l0, h0, mut v0) = anime_rows[pair];
                                                    if indexer_card(&mut cols[0], &mut v0, l0, h0) {
                                                        toggled = Some(pair);
                                                    }
                                                    if pair + 1 < anime_rows.len() {
                                                        let (l1, h1, mut v1) = anime_rows[pair + 1];
                                                        if indexer_card(&mut cols[1], &mut v1, l1, h1) {
                                                            toggled = Some(pair + 1);
                                                        }
                                                    }
                                                });
                                                ui.add_space(4.0);
                                            }
                                            if let Some(idx) = toggled {
                                                let s = &mut self.data.settings.torrent_sources;
                                                match idx {
                                                    0 => s.nyaa = !s.nyaa,
                                                    1 => s.tokyotosho = !s.tokyotosho,
                                                    2 => s.animetosho = !s.animetosho,
                                                    3 => s.bangumi = !s.bangumi,
                                                    4 => s.mikan = !s.mikan,
                                                    5 => s.dmhy = !s.dmhy,
                                                    6 => s.acgnx = !s.acgnx,
                                                    7 => s.subsplease = !s.subsplease,
                                                    8 => s.sukebei = !s.sukebei,
                                                    _ => {}
                                                }
                                                self.settings_dirty = true;
                                            }
                                        },
                                    );
                                }

                                // ---------------------------------------------------
                                // 5. VPN (OPENVPN TORRENT-ONLY SPLIT TUNNEL + UPDATER)
                                // ---------------------------------------------------
                                SettingsSection::Vpn => {
                                    let vpn_pill: (String, &str) = match vpn_st.state {
                                        VpnConnectionState::Connected => (
                                            vpn_st
                                                .bind_address
                                                .clone()
                                                .unwrap_or_else(|| "Connected".into()),
                                            "connected",
                                        ),
                                        VpnConnectionState::Connecting => ("Connecting…".into(), "gold"),
                                        VpnConnectionState::Error => ("Error".into(), "error"),
                                        VpnConnectionState::Disconnected => {
                                            if vpn_st.kill_switch {
                                                ("Kill switch ON".into(), "error")
                                            } else {
                                                ("Disconnected".into(), "ignored")
                                            }
                                        }
                                    };
                                    section_card(
                                        ui,
                                        "OpenVPN Split Tunnel",
                                        Some("Only BitTorrent sockets bind to the VPN adapter. Plex, Live TV, and normal browsing stay on your ISP connection."),
                                        Some((vpn_pill.0.as_str(), vpn_pill.1)),
                                        |ui| {
                                            ui.label(text_semibold(&vpn_st.message, 13.5));
                                            if let Some(ref err) = vpn_st.last_error {
                                                ui.label(RichText::new(err).size(12.0).color(WARN_RED));
                                            }
                                            ui.add_space(6.0);
                                            if setting_toggle_row(
                                                ui,
                                                "Enable OpenVPN auto-connect on launch",
                                                Some("Automatically connects using your imported .ovpn profile when Nightfeed starts."),
                                                &mut self.data.settings.vpn_enabled,
                                            ) {
                                                self.settings_dirty = true;
                                            }
                                            ui.add_space(6.0);
                                            if setting_toggle_row(
                                                ui,
                                                "Kill switch: require VPN for all torrents",
                                                Some("Blocks starting/resuming torrents and pauses active downloads immediately if the VPN disconnects."),
                                                &mut self.data.settings.vpn_require_for_torrents,
                                            ) {
                                                self.settings_dirty = true;
                                            }
                                            ui.add_space(8.0);
                                            divider(ui);
                                            ui.add_space(8.0);
                                            field_label(ui, ".ovpn Profile");
                                            ui.horizontal(|ui| {
                                                Frame::none()
                                                    .fill(BG_INPUT)
                                                    .rounding(Rounding::same(6.0))
                                                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                                                    .inner_margin(egui::Margin::symmetric(10.0, 6.5))
                                                    .show(ui, |ui| {
                                                        ui.label(text_mono(
                                                            vpn_st
                                                                .config_name
                                                                .as_deref()
                                                                .unwrap_or("No .ovpn profile imported"),
                                                            12.0,
                                                            if vpn_st.config_name.is_some() {
                                                                TEXT_PRIMARY
                                                            } else {
                                                                TEXT_MUTED
                                                            },
                                                        ));
                                                    });
                                                if soft_btn(ui, "Import .ovpn…").clicked() {
                                                    do_import_ovpn = true;
                                                }
                                            });
                                            ui.add_space(8.0);
                                            ui.columns(2, |cols| {
                                                cols[0].vertical(|ui| {
                                                    field_label(ui, "VPN Username (optional)");
                                                    if ui
                                                        .add(input_singleline(
                                                            &mut self.data.settings.vpn_username,
                                                            "Username",
                                                            f32::INFINITY,
                                                        ))
                                                        .changed()
                                                    {
                                                        self.settings_dirty = true;
                                                    }
                                                });
                                                cols[1].vertical(|ui| {
                                                    field_label(ui, "VPN Password (optional, never logged)");
                                                    if ui
                                                        .add(
                                                            egui::TextEdit::singleline(
                                                                &mut self.data.settings.vpn_password,
                                                            )
                                                            .password(true)
                                                            .margin(egui::Margin::symmetric(10.0, 7.0))
                                                            .desired_width(f32::INFINITY),
                                                        )
                                                        .changed()
                                                    {
                                                        self.settings_dirty = true;
                                                    }
                                                });
                                            });
                                            ui.add_space(10.0);
                                            ui.horizontal(|ui| {
                                                if vpn_st.state == VpnConnectionState::Connected
                                                    || vpn_st.state == VpnConnectionState::Connecting
                                                {
                                                    if danger_btn(ui, "Disconnect VPN").clicked() {
                                                        do_disconnect_ovpn = true;
                                                    }
                                                } else if primary_btn(ui, "Connect VPN").clicked() {
                                                    do_connect_ovpn = true;
                                                }
                                                if soft_btn(ui, "Re-detect OpenVPN").clicked() {
                                                    do_redetect_ovpn = true;
                                                }
                                            });
                                        },
                                    );

                                    let ovpn_summary =
                                        match (&vpn_st.openvpn_version, &vpn_st.openvpn_path) {
                                            (Some(v), Some(p)) => format!("v{} ({})", v, p),
                                            (None, Some(p)) => p.clone(),
                                            _ => "Not installed on this PC".into(),
                                        };
                                    let ovpn_badge = if self.ovpn_available.is_some() {
                                        Some(("Update available", "gold"))
                                    } else if vpn_st.openvpn_found {
                                        Some(("Installed", "online"))
                                    } else {
                                        Some(("Missing", "error"))
                                    };
                                    section_card(
                                        ui,
                                        "OpenVPN Community Client & Updates",
                                        Some("Checks openvpn.net for the latest official Windows MSI release and lets you download and install on demand."),
                                        ovpn_badge,
                                        |ui| {
                                            field_label(ui, "Detected installation");
                                            ui.label(text_mono(&ovpn_summary, 12.0, TEXT_PRIMARY));
                                            ui.add_space(6.0);
                                            ui.horizontal_wrapped(|ui| {
                                                if ui
                                                    .add_enabled(
                                                        !self.ovpn_checking && !self.ovpn_downloading,
                                                        egui::Button::new(if self.ovpn_checking {
                                                            "Checking OpenVPN…"
                                                        } else {
                                                            "Check OpenVPN update"
                                                        })
                                                        .rounding(Rounding::same(7.0)),
                                                    )
                                                    .clicked()
                                                {
                                                    do_check_ovpn = true;
                                                }
                                                if let Some(ref info) = self.ovpn_available {
                                                    if self.ovpn_installer_path.is_none() {
                                                        let label = match self.ovpn_progress {
                                                            Some(p) if self.ovpn_downloading => {
                                                                format!("Downloading… {}%", p)
                                                            }
                                                            _ => format!(
                                                                "Download OpenVPN v{}",
                                                                info.version
                                                            ),
                                                        };
                                                        if ui
                                                            .add_enabled(
                                                                !self.ovpn_downloading,
                                                                egui::Button::new(label)
                                                                    .rounding(Rounding::same(7.0)),
                                                            )
                                                            .clicked()
                                                        {
                                                            do_download_ovpn = true;
                                                        }
                                                    }
                                                }
                                                if let Some(ref msi) = self.ovpn_installer_path {
                                                    let ver_lbl = self
                                                        .ovpn_available
                                                        .as_ref()
                                                        .map(|i| {
                                                            format!("Install OpenVPN v{}", i.version)
                                                        })
                                                        .unwrap_or_else(|| "Install OpenVPN".into());
                                                    if primary_btn(ui, &ver_lbl).clicked() {
                                                        do_install_ovpn = Some(msi.clone());
                                                    }
                                                }
                                            });
                                            if let Some(ref msg) = self.ovpn_message {
                                                ui.add_space(4.0);
                                                ui.label(
                                                    RichText::new(msg).size(12.0).color(
                                                        if self.ovpn_error.is_some() {
                                                            WARN_RED
                                                        } else if self.ovpn_available.is_some() {
                                                            GOLD
                                                        } else {
                                                            OK_GREEN
                                                        },
                                                    ),
                                                );
                                            }
                                        },
                                    );
                                }

                                // ---------------------------------------------------
                                // 6. LIVE TV (PLEX HDHOMERUN SERVER SETTINGS)
                                // ---------------------------------------------------
                                SettingsSection::LiveTv => {
                                    let ltv_pill = if ltv_st.listening {
                                        ("Online", "online")
                                    } else if ltv_st.enabled {
                                        ("Bind error", "error")
                                    } else {
                                        ("Off", "ignored")
                                    };
                                    section_card(
                                        ui,
                                        "Live TV Tuner Server (Plex HDHomeRun)",
                                        Some("Emulates an HDHomeRun network tuner so Plex Live TV & DVR can play IPTV and Custom Library Channels. Source & lineup management live on the Live TV tab."),
                                        Some(ltv_pill),
                                        |ui| {
                                            if setting_toggle_row(
                                                ui,
                                                "Enable Live TV tuner for Plex",
                                                Some("Plex Pass required. Streams always stay on your ISP path, never the torrent VPN."),
                                                &mut self.data.settings.live_tv_enabled,
                                            ) {
                                                self.settings_dirty = true;
                                            }
                                            ui.add_space(8.0);
                                            divider(ui);
                                            ui.add_space(8.0);
                                            ui.columns(3, |cols| {
                                                cols[0].vertical(|ui| {
                                                    field_label(ui, "Listen Interface");
                                                    let prev_b = self.data.settings.live_tv_bind.clone();
                                                    egui::ComboBox::from_id_salt("ltv_bind")
                                                        .width(190.0)
                                                        .selected_text(if self.data.settings.live_tv_bind == "localhost" {
                                                            "This PC only (127.0.0.1)"
                                                        } else {
                                                            "LAN (0.0.0.0)"
                                                        })
                                                        .show_ui(ui, |ui| {
                                                            ui.selectable_value(&mut self.data.settings.live_tv_bind, "lan".into(), "LAN (0.0.0.0)");
                                                            ui.selectable_value(&mut self.data.settings.live_tv_bind, "localhost".into(), "This PC only (127.0.0.1)");
                                                        });
                                                    if self.data.settings.live_tv_bind != prev_b {
                                                        self.settings_dirty = true;
                                                    }
                                                });
                                                cols[1].vertical(|ui| {
                                                    field_label(ui, "Port");
                                                    if num_edit_u16(ui, "ltv_port", &mut self.data.settings.live_tv_port, 1024, 65535, 110.0) {
                                                        self.settings_dirty = true;
                                                    }
                                                });
                                                cols[2].vertical(|ui| {
                                                    field_label(ui, "Tuners (Simultaneous)");
                                                    if num_edit_usize(ui, "ltv_tuners", &mut self.data.settings.live_tv_tuners, 1, 16, 110.0) {
                                                        self.settings_dirty = true;
                                                    }
                                                });
                                            });
                                            ui.add_space(8.0);
                                            ui.columns(2, |cols| {
                                                cols[0].vertical(|ui| {
                                                    field_label(ui, "Stream Buffer Mode");
                                                    let prev_m = self.data.settings.live_tv_buffer_mode.clone();
                                                    egui::ComboBox::from_id_salt("ltv_buf")
                                                        .width(220.0)
                                                        .selected_text(match self.data.settings.live_tv_buffer_mode.as_str() {
                                                            "off" => "Off (direct proxy)",
                                                            "ffmpeg" => "FFmpeg remux",
                                                            _ => "Memory buffer",
                                                        })
                                                        .show_ui(ui, |ui| {
                                                            ui.selectable_value(&mut self.data.settings.live_tv_buffer_mode, "memory".into(), "Memory buffer");
                                                            ui.selectable_value(&mut self.data.settings.live_tv_buffer_mode, "ffmpeg".into(), "FFmpeg remux");
                                                            ui.selectable_value(&mut self.data.settings.live_tv_buffer_mode, "off".into(), "Off (direct proxy)");
                                                        });
                                                    if self.data.settings.live_tv_buffer_mode != prev_m {
                                                        self.settings_dirty = true;
                                                    }
                                                });
                                                cols[1].vertical(|ui| {
                                                    field_label(ui, "Buffer Size (KB)");
                                                    if num_edit_u64(ui, "ltv_buf_kb", &mut self.data.settings.live_tv_buffer_kb, 64, 16384, 120.0) {
                                                        self.settings_dirty = true;
                                                    }
                                                });
                                            });
                                            ui.add_space(8.0);
                                            field_label(ui, "FFmpeg Path (optional — auto-detected if blank)");
                                            ui.horizontal(|ui| {
                                                let w = (ui.available_width() - 116.0).max(160.0);
                                                if ui
                                                    .add(input_singleline(
                                                        &mut self.data.settings.live_tv_ffmpeg_path,
                                                        ltv_st
                                                            .ffmpeg_path
                                                            .as_deref()
                                                            .unwrap_or("Auto-detect from PATH or C:\\ffmpeg"),
                                                        w,
                                                    ))
                                                    .changed()
                                                {
                                                    self.settings_dirty = true;
                                                }
                                                if soft_btn(ui, "Browse…").clicked() {
                                                    if let Some(p) = rfd::FileDialog::new()
                                                        .add_filter("Executable", &["exe"])
                                                        .pick_file()
                                                    {
                                                        self.data.settings.live_tv_ffmpeg_path =
                                                            p.to_string_lossy().to_string();
                                                        self.settings_dirty = true;
                                                    }
                                                }
                                            });
                                            ui.add_space(10.0);
                                            if soft_btn(ui, "Open Live TV & Channels →").clicked() {
                                                self.tab = Tab::LiveTv;
                                            }
                                        },
                                    );

                                    section_card(
                                        ui,
                                        "Playlist Filtering & Fake EPG Defaults",
                                        Some("Controls adult group filtering and fallback XMLTV schedules when a channel has no guide mapping."),
                                        None,
                                        |ui| {
                                            if setting_toggle_row(
                                                ui,
                                                "Hide adult groups on playlist refresh",
                                                Some("Filters out adult/18+/XXX categories automatically when pulling M3U or Xtream playlists."),
                                                &mut self.data.settings.live_tv_hide_adult,
                                            ) {
                                                self.settings_dirty = true;
                                            }
                                            ui.add_space(6.0);
                                            if setting_toggle_row(
                                                ui,
                                                "Generate fake EPG when guide mapping is missing",
                                                Some("Emits repeating 'Live' blocks so Plex always lets you watch channels without an XMLTV entry."),
                                                &mut self.data.settings.live_tv_fake_epg_missing,
                                            ) {
                                                self.settings_dirty = true;
                                            }
                                            ui.add_space(8.0);
                                            ui.columns(2, |cols| {
                                                cols[0].vertical(|ui| {
                                                    field_label(ui, "Fake EPG Block Length (minutes)");
                                                    let prev_min = self.data.settings.live_tv_fake_epg_minutes;
                                                    egui::ComboBox::from_id_salt("ltv_fake_min")
                                                        .width(140.0)
                                                        .selected_text(format!("{} min", self.data.settings.live_tv_fake_epg_minutes))
                                                        .show_ui(ui, |ui| {
                                                            for m in [30_u32, 60, 120] {
                                                                ui.selectable_value(
                                                                    &mut self.data.settings.live_tv_fake_epg_minutes,
                                                                    m,
                                                                    format!("{} min", m),
                                                                );
                                                            }
                                                        });
                                                    if self.data.settings.live_tv_fake_epg_minutes != prev_min {
                                                        self.settings_dirty = true;
                                                    }
                                                });
                                                cols[1].vertical(|ui| {
                                                    field_label(ui, "Fake EPG Days Ahead (1–7)");
                                                    if num_edit_u32(ui, "ltv_fake_days", &mut self.data.settings.live_tv_fake_epg_days, 1, 7, 100.0) {
                                                        self.settings_dirty = true;
                                                    }
                                                });
                                            });
                                        },
                                    );
                                }

                                // ---------------------------------------------------
                                // 7. TELEGRAM BOT
                                // ---------------------------------------------------
                                SettingsSection::Telegram => {
                                    let tg_pill = if tg_st.polling {
                                        ("Polling active", "online")
                                    } else if tg_st.enabled {
                                        ("Check token", "error")
                                    } else {
                                        ("Off", "ignored")
                                    };
                                    section_card(
                                        ui,
                                        "Telegram Bot Integration",
                                        Some("Approve requests, check status, and get download alerts directly in Telegram."),
                                        Some(tg_pill),
                                        |ui| {
                                            if setting_toggle_row(
                                                ui,
                                                "Enable Telegram bot polling",
                                                Some("Polls api.telegram.org in the background. Save to start or stop."),
                                                &mut self.data.settings.telegram_enabled,
                                            ) {
                                                self.settings_dirty = true;
                                            }
                                            ui.add_space(8.0);
                                            field_label(ui, "Bot Token (from @BotFather — never logged)");
                                            if ui
                                                .add(
                                                    egui::TextEdit::singleline(
                                                        &mut self.data.settings.telegram_bot_token,
                                                    )
                                                    .password(true)
                                                    .hint_text("123456:ABC-DEF…")
                                                    .margin(egui::Margin::symmetric(10.0, 7.0))
                                                    .desired_width(f32::INFINITY),
                                                )
                                                .changed()
                                            {
                                                self.settings_dirty = true;
                                            }
                                            ui.add_space(8.0);
                                            ui.columns(2, |cols| {
                                                cols[0].vertical(|ui| {
                                                    field_label(ui, "Admin Chat ID(s)");
                                                    if ui
                                                        .add(input_singleline(
                                                            &mut self.data.settings.telegram_admin_chat_ids,
                                                            "Comma-separated IDs (full commands + approvals)",
                                                            f32::INFINITY,
                                                        ))
                                                        .changed()
                                                    {
                                                        self.data.settings.telegram_allowed_chat_ids =
                                                            self.data.settings.telegram_admin_chat_ids.clone();
                                                        self.settings_dirty = true;
                                                    }
                                                });
                                                cols[1].vertical(|ui| {
                                                    field_label(ui, "Request-Only Chat ID(s)");
                                                    if ui
                                                        .add(input_singleline(
                                                            &mut self.data.settings.telegram_request_chat_ids,
                                                            "Comma-separated IDs (requests only)",
                                                            f32::INFINITY,
                                                        ))
                                                        .changed()
                                                    {
                                                        self.settings_dirty = true;
                                                    }
                                                });
                                            });
                                            ui.add_space(8.0);
                                            divider(ui);
                                            ui.add_space(8.0);
                                            if setting_toggle_row(
                                                ui,
                                                "Daily download briefing",
                                                Some("Sends a 24-hour completion summary to admin chats once a day."),
                                                &mut self.data.settings.telegram_daily_briefing,
                                            ) {
                                                self.settings_dirty = true;
                                            }
                                            if self.data.settings.telegram_daily_briefing {
                                                ui.add_space(6.0);
                                                setting_row(
                                                    ui,
                                                    "Briefing hour (0–23 local time)",
                                                    None,
                                                    |ui| {
                                                        ui.horizontal(|ui| {
                                                            if num_edit_u8(
                                                                ui,
                                                                "tg_brief_hr",
                                                                &mut self.data.settings.telegram_daily_briefing_hour,
                                                                0,
                                                                23,
                                                                68.0,
                                                            ) {
                                                                self.settings_dirty = true;
                                                            }
                                                            ui.label(text_dim(":00", 12.5));
                                                        });
                                                    },
                                                );
                                            }
                                            ui.add_space(10.0);
                                            ui.horizontal(|ui| {
                                                if ui
                                                    .add_enabled(
                                                        !self.tg_testing,
                                                        egui::Button::new(if self.tg_testing {
                                                            "Sending…"
                                                        } else {
                                                            "Send test message"
                                                        })
                                                        .rounding(Rounding::same(7.0)),
                                                    )
                                                    .clicked()
                                                {
                                                    do_test_tg = true;
                                                }
                                                ui.label(text_dim(
                                                    format!(
                                                        "Loaded: {} admin · {} request chat(s)",
                                                        tg_st.admin_chat_id_count,
                                                        tg_st.request_chat_id_count
                                                    ),
                                                    12.0,
                                                ));
                                            });
                                            if let Some(ref err) = tg_st.last_error {
                                                ui.label(RichText::new(err).size(12.0).color(WARN_RED));
                                            }
                                        },
                                    );
                                }

                                // ---------------------------------------------------
                                // 8. WEB REQUEST PORTAL
                                // ---------------------------------------------------
                                SettingsSection::WebPortal => {
                                    let portal_pill = if portal_st.listening {
                                        ("Listening", "online")
                                    } else if portal_st.enabled {
                                        ("Error", "error")
                                    } else {
                                        ("Off", "ignored")
                                    };
                                    section_card(
                                        ui,
                                        "Web Request Portal",
                                        Some("Browser page for family/friends to request movies and TV shows ('/' public, '/admin' password protected)."),
                                        Some(portal_pill),
                                        |ui| {
                                            if setting_toggle_row(
                                                ui,
                                                "Enable local web portal",
                                                Some("Runs an embedded HTTP server compatible with Electron's scrypt admin password hash."),
                                                &mut self.data.settings.web_portal_enabled,
                                            ) {
                                                self.settings_dirty = true;
                                            }
                                            ui.add_space(8.0);
                                            ui.columns(2, |cols| {
                                                cols[0].vertical(|ui| {
                                                    field_label(ui, "Port");
                                                    if num_edit_u16(ui, "portal_port", &mut self.data.settings.web_portal_port, 1024, 65535, 110.0) {
                                                        self.settings_dirty = true;
                                                    }
                                                });
                                                cols[1].vertical(|ui| {
                                                    field_label(ui, "Bind Address");
                                                    let prev_b = self.data.settings.web_portal_bind.clone();
                                                    egui::ComboBox::from_id_salt("portal_bind")
                                                        .width(200.0)
                                                        .selected_text(if self.data.settings.web_portal_bind == "lan" {
                                                            "LAN (0.0.0.0)"
                                                        } else {
                                                            "Localhost only (127.0.0.1)"
                                                        })
                                                        .show_ui(ui, |ui| {
                                                            ui.selectable_value(&mut self.data.settings.web_portal_bind, "localhost".into(), "Localhost only (127.0.0.1)");
                                                            ui.selectable_value(&mut self.data.settings.web_portal_bind, "lan".into(), "LAN (0.0.0.0)");
                                                        });
                                                    if self.data.settings.web_portal_bind != prev_b {
                                                        self.settings_dirty = true;
                                                    }
                                                });
                                            });
                                            ui.add_space(8.0);
                                            field_label(ui, "Admin Password (stored as scrypt hash)");
                                            ui.horizontal(|ui| {
                                                let w = (ui.available_width() - 134.0).max(160.0);
                                                ui.add(
                                                    egui::TextEdit::singleline(&mut self.portal_new_password)
                                                        .password(true)
                                                        .margin(egui::Margin::symmetric(10.0, 7.0))
                                                        .hint_text(if self.data.settings.web_portal_admin_password_hash.is_empty() {
                                                            "Enter new admin password…"
                                                        } else {
                                                            "Password set — enter new password to change"
                                                        })
                                                        .desired_width(w),
                                                );
                                                if soft_btn(ui, "Set password").clicked() {
                                                    do_set_portal_pw = true;
                                                }
                                            });
                                            if !portal_st.urls.is_empty() {
                                                ui.add_space(8.0);
                                                ui.horizontal_wrapped(|ui| {
                                                    for u in &portal_st.urls {
                                                        if small_soft_btn(ui, &format!("Open {}", u)).clicked() {
                                                            let _ = open::that(u);
                                                        }
                                                    }
                                                });
                                            }
                                        },
                                    );
                                }

                                // ---------------------------------------------------
                                // 9. FTP AUTO-UPLOAD
                                // ---------------------------------------------------
                                SettingsSection::Ftp => {
                                    let ftp_pill = if self.data.settings.ftp_enabled {
                                        ("Enabled", "online")
                                    } else {
                                        ("Off", "ignored")
                                    };
                                    section_card(
                                        ui,
                                        "FTP Auto-Upload",
                                        Some("Automatically uploads a copy of finished, verified videos to a remote FTP server."),
                                        Some(ftp_pill),
                                        |ui| {
                                            if setting_toggle_row(
                                                ui,
                                                "Upload finished downloads via FTP",
                                                Some("Local library files are always kept even if an FTP upload fails."),
                                                &mut self.data.settings.ftp_enabled,
                                            ) {
                                                self.settings_dirty = true;
                                            }
                                            ui.add_space(8.0);
                                            ui.columns(2, |cols| {
                                                cols[0].vertical(|ui| {
                                                    field_label(ui, "FTP Host");
                                                    if ui
                                                        .add(input_singleline(
                                                            &mut self.data.settings.ftp_host,
                                                            "ftp.example.com",
                                                            f32::INFINITY,
                                                        ))
                                                        .changed()
                                                    {
                                                        self.settings_dirty = true;
                                                    }
                                                });
                                                cols[1].vertical(|ui| {
                                                    field_label(ui, "Port");
                                                    if num_edit_u16(ui, "ftp_port", &mut self.data.settings.ftp_port, 1, 65535, 110.0) {
                                                        self.settings_dirty = true;
                                                    }
                                                });
                                            });
                                            ui.add_space(8.0);
                                            ui.columns(2, |cols| {
                                                cols[0].vertical(|ui| {
                                                    field_label(ui, "Username");
                                                    if ui
                                                        .add(input_singleline(
                                                            &mut self.data.settings.ftp_user,
                                                            "FTP username",
                                                            f32::INFINITY,
                                                        ))
                                                        .changed()
                                                    {
                                                        self.settings_dirty = true;
                                                    }
                                                });
                                                cols[1].vertical(|ui| {
                                                    field_label(ui, "Password (never logged)");
                                                    if ui
                                                        .add(
                                                            egui::TextEdit::singleline(&mut self.data.settings.ftp_password)
                                                                .password(true)
                                                                .margin(egui::Margin::symmetric(10.0, 7.0))
                                                                .desired_width(f32::INFINITY),
                                                        )
                                                        .changed()
                                                    {
                                                        self.settings_dirty = true;
                                                    }
                                                });
                                            });
                                            ui.add_space(8.0);
                                            field_label(ui, "Remote Base Path");
                                            ui.horizontal(|ui| {
                                                let w = (ui.available_width() - 122.0).max(160.0);
                                                if ui
                                                    .add(input_singleline(
                                                        &mut self.data.settings.ftp_remote_base_path,
                                                        "/media/nightfeed",
                                                        w,
                                                    ))
                                                    .changed()
                                                {
                                                    self.settings_dirty = true;
                                                }
                                                if ui
                                                    .add_enabled(
                                                        !self.ftp_testing,
                                                        egui::Button::new(if self.ftp_testing {
                                                            "Testing…"
                                                        } else {
                                                            "Test FTP"
                                                        })
                                                        .rounding(Rounding::same(7.0)),
                                                    )
                                                    .clicked()
                                                {
                                                    do_test_ftp = true;
                                                }
                                            });
                                        },
                                    );
                                }

                                // ---------------------------------------------------
                                // 10. AI AGENTS (MCP SERVER)
                                // ---------------------------------------------------
                                SettingsSection::Mcp => {
                                    let mcp_pill = if mcp_st.running {
                                        ("Running", "online")
                                    } else if mcp_st.enabled {
                                        ("Error", "error")
                                    } else {
                                        ("Off", "ignored")
                                    };
                                    section_card(
                                        ui,
                                        "MCP Server (AI Agent Control)",
                                        Some("Localhost-only Model Context Protocol HTTP server allowing AI agents to search, add, and manage your library without accessing tokens or passwords."),
                                        Some(mcp_pill),
                                        |ui| {
                                            if setting_toggle_row(
                                                ui,
                                                "Enable localhost MCP HTTP server",
                                                Some("Listens on 127.0.0.1 only using Bearer token auth."),
                                                &mut self.data.settings.mcp_enabled,
                                            ) {
                                                self.settings_dirty = true;
                                            }
                                            ui.add_space(8.0);
                                            ui.columns(2, |cols| {
                                                cols[0].vertical(|ui| {
                                                    field_label(ui, "Port");
                                                    if num_edit_u16(ui, "mcp_port", &mut self.data.settings.mcp_port, 1024, 65535, 110.0) {
                                                        self.settings_dirty = true;
                                                    }
                                                });
                                                cols[1].vertical(|ui| {
                                                    field_label(ui, "Bearer Token");
                                                    if ui
                                                        .add(input_singleline(
                                                            &mut self.data.settings.mcp_token,
                                                            "Auto-generated bearer token",
                                                            f32::INFINITY,
                                                        ))
                                                        .changed()
                                                    {
                                                        self.settings_dirty = true;
                                                    }
                                                });
                                            });
                                            ui.add_space(8.0);
                                            ui.horizontal(|ui| {
                                                if soft_btn(ui, "Copy agent config").clicked() {
                                                    do_copy_mcp = true;
                                                }
                                                if soft_btn(ui, "Regenerate token").clicked() {
                                                    do_regen_mcp = true;
                                                }
                                            });
                                            if mcp_st.running {
                                                ui.add_space(4.0);
                                                ui.label(text_mono(
                                                    format!("Endpoint: {}", mcp_st.url),
                                                    11.5,
                                                    TEXT_MUTED,
                                                ));
                                            }
                                        },
                                    );
                                }

                                // ---------------------------------------------------
                                // 11. UPDATES, RELEASE CHANNEL, BACKUP & ABOUT
                                // ---------------------------------------------------
                                SettingsSection::UpdatesBackup => {
                                    let upd_pill = if self.update_available.is_some() {
                                        ("Update ready", "gold")
                                    } else if self.data.settings.update_channel == "beta" {
                                        ("Beta · Rust", "gold")
                                    } else {
                                        ("Stable · Electron", "info")
                                    };
                                    section_card(
                                        ui,
                                        "Updates & Release Channel",
                                        Some("Switch freely between Stable (Electron) and Beta (Native Rust) — both share the exact same data folder."),
                                        Some(upd_pill),
                                        |ui| {
                                            ui.columns(2, |cols| {
                                                cols[0].vertical(|ui| {
                                                    field_label(ui, "Running Version");
                                                    ui.label(text_semibold(
                                                        format!("v{} (Native Rust Beta)", APP_VERSION),
                                                        14.5,
                                                    ));
                                                });
                                                cols[1].vertical(|ui| {
                                                    field_label(ui, "Release Channel");
                                                    let prev = self.data.settings.update_channel.clone();
                                                    egui::ComboBox::from_id_salt("update_channel")
                                                        .width(240.0)
                                                        .selected_text(if self.data.settings.update_channel == "stable" {
                                                            "Stable (Electron)"
                                                        } else {
                                                            "Beta (Native Rust rewrite)"
                                                        })
                                                        .show_ui(ui, |ui| {
                                                            ui.selectable_value(&mut self.data.settings.update_channel, "stable".into(), "Stable (Electron)");
                                                            ui.selectable_value(&mut self.data.settings.update_channel, "beta".into(), "Beta (Native Rust rewrite)");
                                                        });
                                                    if self.data.settings.update_channel != prev {
                                                        self.settings_dirty = true;
                                                        self.update_available = None;
                                                        self.update_installer_path = None;
                                                        self.update_message = Some(
                                                            "Channel changed — click Check for updates to switch builds".into(),
                                                        );
                                                    }
                                                });
                                            });
                                            ui.add_space(10.0);
                                            ui.horizontal_wrapped(|ui| {
                                                if ui
                                                    .add_enabled(
                                                        !self.update_checking && !self.update_downloading,
                                                        egui::Button::new(if self.update_checking {
                                                            "Checking…"
                                                        } else {
                                                            "Check for updates"
                                                        })
                                                        .rounding(Rounding::same(7.0)),
                                                    )
                                                    .clicked()
                                                {
                                                    do_check_updates = true;
                                                }
                                                if self.update_available.is_some()
                                                    && self.update_installer_path.is_none()
                                                {
                                                    if ui
                                                        .add_enabled(
                                                            !self.update_downloading,
                                                            egui::Button::new(
                                                                match self.update_progress {
                                                                    Some(p) if self.update_downloading => {
                                                                        format!("Downloading {}%", p)
                                                                    }
                                                                    _ => "Download installer".into(),
                                                                },
                                                            )
                                                            .rounding(Rounding::same(7.0)),
                                                        )
                                                        .clicked()
                                                    {
                                                        do_download_update = true;
                                                    }
                                                }
                                                if let Some(ref installer) = self.update_installer_path {
                                                    if primary_btn(ui, "Restart & install").clicked() {
                                                        do_install_update = Some(installer.clone());
                                                    }
                                                }
                                            });
                                            if let Some(ref msg) = self.update_message {
                                                ui.add_space(4.0);
                                                ui.label(
                                                    RichText::new(msg).size(12.5).color(
                                                        if self.update_error.is_some() {
                                                            WARN_RED
                                                        } else {
                                                            TEXT_SECONDARY
                                                        },
                                                    ),
                                                );
                                            }
                                        },
                                    );

                                    section_card(
                                        ui,
                                        "Backup & Restore",
                                        Some("Exports or restores a full JSON snapshot of settings, TV shows, movies, episode overrides, and Live TV lineup."),
                                        None,
                                        |ui| {
                                            field_label(ui, "Shared Store File");
                                            ui.label(text_mono(
                                                store::store_path().display().to_string(),
                                                12.0,
                                                TEXT_SECONDARY,
                                            ));
                                            ui.add_space(8.0);
                                            ui.horizontal_wrapped(|ui| {
                                                if soft_btn(ui, "Export backup JSON…").clicked() {
                                                    do_export_backup = true;
                                                }
                                                if soft_btn(ui, "Import backup JSON…").clicked() {
                                                    do_pick_import_backup = true;
                                                }
                                                if ghost_btn(ui, "Open data folder").clicked() {
                                                    let _ = open::that(store::app_data_dir());
                                                }
                                            });
                                            let pending_info = self.import_backup_pending.as_ref().map(|(path, preview)| {
                                                (
                                                    path.file_name()
                                                        .and_then(|n| n.to_str())
                                                        .unwrap_or("backup.json")
                                                        .to_string(),
                                                    preview.shows.len(),
                                                    preview.movies.len(),
                                                )
                                            });
                                            if let Some((fname, sc, mc)) = pending_info {
                                                ui.add_space(10.0);
                                                Frame::none()
                                                    .fill(Color32::from_rgb(42, 21, 23))
                                                    .rounding(Rounding::same(8.0))
                                                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(112, 46, 50)))
                                                    .inner_margin(egui::Margin::symmetric(14.0, 12.0))
                                                    .show(ui, |ui| {
                                                        ui.label(
                                                            RichText::new(format!(
                                                                "Replace ALL current Nightfeed data with {} ({} shows, {} movies)?",
                                                                fname, sc, mc
                                                            ))
                                                            .family(font_semibold())
                                                            .size(12.5)
                                                            .color(WARN_RED),
                                                        );
                                                        ui.add_space(6.0);
                                                        ui.horizontal(|ui| {
                                                            if danger_btn(ui, "Confirm restore").clicked() {
                                                                do_confirm_import_backup = true;
                                                            }
                                                            if soft_btn(ui, "Cancel").clicked() {
                                                                self.import_backup_pending = None;
                                                            }
                                                        });
                                                    });
                                            }
                                        },
                                    );
                                }
                            }
                        });
                        ui.add_space(24.0);
                    });
            });
        });

        let ctx = ui.ctx().clone();
        if do_check_updates {
            self.check_updates(&ctx);
        }
        if do_download_update {
            self.download_update(&ctx);
        }
        if let Some(installer) = do_install_update {
            self.flush_state_before_exit();
            self.vpn.disconnect();
            if let Err(e) = updater::launch_installer_and_exit(&installer) {
                self.set_toast(format!("Install launch failed: {}", e), true);
            }
        }
        if do_check_ovpn {
            self.check_openvpn_updates(&ctx);
        }
        if do_redetect_ovpn {
            let vpn = self.vpn.clone();
            let tx = self.bg_tx.clone();
            let c = ctx.clone();
            self.rt.spawn_blocking(move || {
                vpn.refresh_openvpn_installation();
                let st = vpn.status();
                let _ = tx.send(BgEvent::OpenVpnRedetected {
                    found: st.openvpn_found,
                    version: st.openvpn_version,
                });
                c.request_repaint();
            });
        }
        if do_download_ovpn {
            self.download_openvpn_update(&ctx);
        }
        if let Some(msi) = do_install_ovpn {
            if vpn_st.state == VpnConnectionState::Connected
                || vpn_st.state == VpnConnectionState::Connecting
            {
                self.vpn.disconnect();
            }
            match vpn::launch_openvpn_installer(&msi) {
                Ok(()) => self.set_toast(
                    "OpenVPN installer launched — click Re-detect after setup finishes",
                    false,
                ),
                Err(e) => self.set_toast(format!("Could not launch OpenVPN installer: {}", e), true),
            }
        }
        if do_import_ovpn {
            if let Some(src) = rfd::FileDialog::new()
                .add_filter("OpenVPN config", &["ovpn"])
                .pick_file()
            {
                match vpn::import_ovpn_config(&src) {
                    Ok((dest, name)) => {
                        self.data.settings.vpn_config_path = dest;
                        self.data.settings.vpn_config_name = name.clone();
                        self.persist();
                        self.set_toast(format!("Imported {}", name), false);
                    }
                    Err(e) => self.set_toast(format!("Import failed: {}", e), true),
                }
            }
        }
        if do_disconnect_ovpn {
            self.vpn.disconnect_async();
        }
        if do_connect_ovpn {
            self.persist();
            self.vpn.connect(self.data.settings.clone());
        }
        if do_test_tg {
            self.test_telegram(&ctx);
        }
        if do_test_ftp {
            self.test_ftp(&ctx);
        }
        if do_set_portal_pw {
            let pw = self.portal_new_password.trim().to_string();
            if pw.len() < 4 {
                self.set_toast("Password must be at least 4 characters", true);
            } else {
                self.data.settings.web_portal_admin_password_hash =
                    web_portal::hash_web_portal_password(&pw);
                if self.data.settings.web_portal_session_secret.trim().is_empty() {
                    self.data.settings.web_portal_session_secret =
                        web_portal::generate_session_secret();
                }
                self.portal_new_password.clear();
                self.persist();
                self.set_toast("Web portal admin password updated (scrypt)", false);
            }
        }
        if do_regen_mcp {
            self.data.settings.mcp_token = mcp::generate_mcp_token();
            self.persist();
            self.set_toast("MCP token regenerated", false);
        }
        if do_copy_mcp {
            let snippet = serde_json::json!({
                "url": mcp_st.url,
                "headers": {
                    "Authorization": format!("Bearer {}", self.data.settings.mcp_token.trim())
                }
            });
            ui.output_mut(|o| {
                o.copied_text = serde_json::to_string_pretty(&snippet).unwrap_or_default();
            });
            self.set_toast("Copied MCP HTTP config to clipboard", false);
        }
        if do_export_backup {
            if let Some(dest) = rfd::FileDialog::new()
                .set_file_name(format!(
                    "nightfeed-backup-{}.json",
                    Local::now().format("%Y-%m-%d")
                ))
                .add_filter("JSON", &["json"])
                .save_file()
            {
                match serde_json::to_string_pretty(&self.data)
                    .map_err(|e| e.to_string())
                    .and_then(|j| std::fs::write(&dest, j).map_err(|e| e.to_string()))
                {
                    Ok(_) => self.set_toast("Backup exported", false),
                    Err(e) => self.set_toast(format!("Export failed: {}", e), true),
                }
            }
        }
        if do_pick_import_backup {
            if let Some(src) = rfd::FileDialog::new()
                .add_filter("Nightfeed Backup JSON", &["json"])
                .pick_file()
            {
                match std::fs::read_to_string(&src)
                    .map_err(|e| e.to_string())
                    .and_then(|raw| {
                        serde_json::from_str::<AppData>(raw.trim_start_matches('\u{feff}'))
                            .map_err(|e| e.to_string())
                    }) {
                    Ok(parsed) => {
                        self.import_backup_pending = Some((src, parsed));
                    }
                    Err(e) => self.set_toast(format!("Invalid backup file: {}", e), true),
                }
            }
        }
        if do_confirm_import_backup {
            if let Some((_, mut imported)) = self.import_backup_pending.take() {
                normalize_settings(&mut imported.settings);
                let sc = imported.shows.len();
                let mc = imported.movies.len();
                self.data = imported;
                self.settings_dirty = false;
                self.persist();
                self.start_local_disk_scan(&ctx, false);
                self.set_toast(
                    format!("Backup restored ({} shows, {} movies)", sc, mc),
                    false,
                );
            }
        }
    }

    fn render_logs(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(text_bold("Activity Log", 26.0));
                let meta = match &self.log_path {
                    Some(p) => {
                        let sz = if self.log_size_bytes >= 1024 * 1024 {
                            format!("{:.2} MB", self.log_size_bytes as f64 / (1024.0 * 1024.0))
                        } else {
                            format!("{:.1} KB", self.log_size_bytes as f64 / 1024.0)
                        };
                        format!("{}  ·  {}  ·  7-day retention", p.display(), sz)
                    }
                    None => "No log file yet · 7-day retention".into(),
                };
                ui.label(text_mono(meta, 11.5, TEXT_MUTED));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if soft_btn(ui, "Open folder").clicked() {
                    let _ = open::that(store::logs_dir());
                }
                if soft_btn(ui, "Copy").clicked() {
                    ui.output_mut(|o| o.copied_text = self.log_text.clone());
                    self.set_toast("Copied activity log to clipboard", false);
                }
                if soft_btn(ui, "Refresh").clicked() {
                    self.reload_logs_async(ui.ctx());
                }
                ui.checkbox(&mut self.log_live, "Live");
                ui.checkbox(&mut self.log_newest_bottom, "Newest at bottom");
                ui.add(input_singleline(
                    &mut self.log_filter,
                    "Filter log lines…",
                    200.0,
                ));
            });
        });
        ui.add_space(10.0);
        let q = self.log_filter.trim().to_ascii_lowercase();
        let mut lines: Vec<&str> = if q.is_empty() {
            self.log_text.lines().collect()
        } else {
            self.log_text
                .lines()
                .filter(|l| l.to_ascii_lowercase().contains(&q))
                .collect()
        };
        if !self.log_newest_bottom {
            lines.reverse();
        }
        let shown = lines.join("\n");
        ScrollArea::both()
            .stick_to_bottom(self.log_newest_bottom)
            .show(ui, |ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut shown.as_str())
                        .font(egui::TextStyle::Monospace)
                        .desired_width(f32::INFINITY),
                );
            });
    }

    fn render_library_count(&mut self, ui: &mut Ui) {
        let total_shows = self.data.shows.len();
        let total_eps: usize = self.data.shows.iter().map(|s| s.total_episodes()).sum();
        let dl_eps: usize = self.data.shows.iter().map(|s| s.downloaded_count()).sum();
        let miss_eps: usize = self.data.shows.iter().map(|s| s.missing_count()).sum();
        let total_movies = self.data.movies.len();
        let dl_movies = self
            .data
            .movies
            .iter()
            .filter(|m| m.status == "downloaded")
            .count();

        ui.label(text_bold("Library Count", 26.0));
        ui.label(text_dim(
            "Live overview of your TV shows, episodes, and movie library progress",
            13.0,
        ));
        ui.add_space(14.0);

        ScrollArea::vertical().show(ui, |ui| {
            let full_w = ui.available_width();
            let half_w = ((full_w - 14.0) / 2.0).max(260.0);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 14.0;
                ui.allocate_ui(Vec2::new(half_w, 0.0), |ui| {
                    card(ui, |ui| {
                        ui.label(text_semibold("TV Shows & Episodes", 15.0));
                        ui.add_space(8.0);
                        ui.label(text_bold(format!("{} shows", total_shows), 22.0));
                        let ep_frac = if total_eps > 0 {
                            dl_eps as f32 / total_eps as f32
                        } else {
                            0.0
                        };
                        ui.add_space(6.0);
                        slim_progress(ui, ep_frac, ui.available_width());
                        ui.add_space(6.0);
                        ui.label(text_dim(
                            format!(
                                "{} / {} episodes downloaded ({:.1}%) · {} missing",
                                dl_eps,
                                total_eps,
                                ep_frac * 100.0,
                                miss_eps
                            ),
                            12.5,
                        ));
                    });
                });
                ui.allocate_ui(Vec2::new(half_w, 0.0), |ui| {
                    card(ui, |ui| {
                        ui.label(text_semibold("Movies", 15.0));
                        ui.add_space(8.0);
                        ui.label(text_bold(format!("{} movies", total_movies), 22.0));
                        let mv_frac = if total_movies > 0 {
                            dl_movies as f32 / total_movies as f32
                        } else {
                            0.0
                        };
                        ui.add_space(6.0);
                        slim_progress(ui, mv_frac, ui.available_width());
                        ui.add_space(6.0);
                        ui.label(text_dim(
                            format!(
                                "{} / {} downloaded ({:.1}%) · {} missing",
                                dl_movies,
                                total_movies,
                                mv_frac * 100.0,
                                total_movies.saturating_sub(dl_movies)
                            ),
                            12.5,
                        ));
                    });
                });
            });

            ui.add_space(14.0);
            let mut by_status: HashMap<String, usize> = HashMap::new();
            for s in &self.data.shows {
                let st = if s.status.trim().is_empty() {
                    "Unknown".to_string()
                } else {
                    s.status.clone()
                };
                *by_status.entry(st).or_default() += 1;
            }
            let mut st_rows: Vec<(String, usize)> = by_status.into_iter().collect();
            st_rows.sort_by(|a, b| b.1.cmp(&a.1));
            card(ui, |ui| {
                ui.label(text_semibold("Show Status Breakdown", 15.0));
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    for (name, cnt) in st_rows {
                        let kind = match name.to_ascii_lowercase().as_str() {
                            "running" => "online",
                            "ended" => "ignored",
                            _ => "info",
                        };
                        badge(ui, &format!("{}: {}", name, cnt), kind);
                    }
                });
            });

            ui.add_space(14.0);
            let mut top_missing: Vec<(i64, String, usize, usize, usize)> = self
                .data
                .shows
                .iter()
                .map(|s| {
                    (
                        s.tmdb_id,
                        s.name.clone(),
                        s.missing_count(),
                        s.downloaded_count(),
                        s.total_episodes(),
                    )
                })
                .filter(|x| x.2 > 0)
                .collect();
            top_missing.sort_by(|a, b| b.2.cmp(&a.2));
            top_missing.truncate(8);

            let mut open_show: Option<i64> = None;
            card(ui, |ui| {
                ui.label(text_semibold("Top Shows With Missing Episodes", 15.0));
                ui.add_space(8.0);
                if top_missing.is_empty() {
                    ui.label(text_dim("All tracked episodes are downloaded or ignored!", 13.0));
                } else {
                    for (id, name, miss, dl, tot) in top_missing {
                        ui.horizontal(|ui| {
                            ui.label(text_semibold(&name, 13.5));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if small_soft_btn(ui, "Open").clicked() {
                                    open_show = Some(id);
                                }
                                badge(ui, &format!("{} missing", miss), "missing");
                                ui.label(text_dim(format!("{}/{}", dl, tot), 12.0));
                            });
                        });
                        divider(ui);
                    }
                }
            });
            if let Some(id) = open_show {
                self.selected_show_id = Some(id);
                self.selected_season = self
                    .data
                    .shows
                    .iter()
                    .find(|s| s.tmdb_id == id)
                    .and_then(|s| s.seasons.last().map(|se| se.season_number));
                self.tab = Tab::Library;
            }
        });
    }

    fn render_plex_control(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(text_bold("Plex Media Server Control", 26.0));
                ui.label(text_dim(
                    "Monitor & control local Plex Media Server and active viewing sessions",
                    13.0,
                ));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if soft_btn(ui, if self.plex_loading { "Refreshing…" } else { "Refresh" }).clicked()
                {
                    let ctx = ui.ctx().clone();
                    self.refresh_plex_status(&ctx);
                }
                if soft_btn(ui, "Open web").clicked() {
                    let _ = open::that(&self.plex_status.web_url);
                }
            });
        });
        ui.add_space(12.0);

        let st = self.plex_status.clone();
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(text_semibold("Server Status", 15.0));
                ui.add_space(8.0);
                if st.running {
                    badge(ui, "Running", "online");
                } else if st.found {
                    badge(ui, "Stopped", "error");
                } else {
                    badge(ui, "Not installed", "ignored");
                }
                if let Some(ref v) = st.version {
                    ui.label(text_mono(format!("v{}", v), 12.0, TEXT_SECONDARY));
                }
            });
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(text_dim(
                    format!(
                        "PID: {}  ·  Memory: {}  ·  Processes: {}",
                        st.pid.map(|p| p.to_string()).unwrap_or_else(|| "—".into()),
                        st.memory_mb
                            .map(|m| format!("{:.1} MB", m))
                            .unwrap_or_else(|| "—".into()),
                        st.process_count
                    ),
                    12.5,
                ));
            });
            if let Some(ref p) = st.exe_path {
                ui.add_space(4.0);
                ui.label(text_mono(p, 11.0, TEXT_MUTED));
            }
            if let Some(ref err) = st.error {
                ui.add_space(4.0);
                ui.label(RichText::new(err).size(12.0).color(WARN_RED));
            }
            ui.add_space(12.0);
            ui.horizontal_wrapped(|ui| {
                let ctx = ui.ctx().clone();
                if primary_btn(ui, "Start").clicked() {
                    self.run_plex_action(&ctx, "start");
                }
                if soft_btn(ui, "Stop").clicked() {
                    self.run_plex_action(&ctx, "stop");
                }
                if soft_btn(ui, "Restart").clicked() {
                    self.run_plex_action(&ctx, "restart");
                }
                if danger_btn(ui, "Kill").clicked() {
                    self.run_plex_action(&ctx, "kill");
                }
            });
        });

        ui.add_space(12.0);
        card(ui, |ui| {
            ui.label(text_semibold(
                format!("Active Watching Sessions ({})", st.sessions.len()),
                15.0,
            ));
            ui.add_space(8.0);
            if st.sessions.is_empty() {
                ui.label(text_dim(
                    if self.plex_token_input.trim().is_empty() {
                        "Add your Plex token below to view active watching sessions."
                    } else {
                        "Nobody is currently streaming from Plex."
                    },
                    12.5,
                ));
            } else {
                for sess in &st.sessions {
                    ui.horizontal(|ui| {
                        badge(ui, &sess.state, "online");
                        ui.label(text_semibold(&sess.user, 13.0));
                        ui.label(text_dim(&sess.title, 13.0));
                        if !sess.player.is_empty() {
                            ui.label(text_muted(format!("({})", sess.player), 11.5));
                        }
                    });
                    divider(ui);
                }
            }
        });

        ui.add_space(12.0);
        card(ui, |ui| {
            ui.label(text_semibold("Plex Token (shared with Electron addon)", 14.5));
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let w = (ui.available_width() - 180.0).max(180.0);
                ui.add(
                    egui::TextEdit::singleline(&mut self.plex_token_input)
                        .password(true)
                        .hint_text("X-Plex-Token")
                        .desired_width(w),
                );
                if primary_btn(ui, "Save token").clicked() {
                    let _ = addons::set_addon_setting(
                        "nightfeed.plex-control",
                        "plexToken",
                        self.plex_token_input.trim(),
                    );
                    self.set_toast("Saved Plex token", false);
                    let ctx = ui.ctx().clone();
                    self.refresh_plex_status(&ctx);
                }
                if !self.plex_token_input.is_empty() && ghost_btn(ui, "Remove").clicked() {
                    self.plex_token_input.clear();
                    let _ = addons::set_addon_setting("nightfeed.plex-control", "plexToken", "");
                    self.set_toast("Removed Plex token", false);
                }
            });
        });
    }

    fn render_folder_scan_modal(&mut self, ctx: &egui::Context) {
        if !self.scan_modal_open {
            return;
        }
        let mut open = self.scan_modal_open;
        let mut trigger_scan = false;
        let mut trigger_import = false;
        egui::Window::new("Scan Folders & Mass Import")
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_width(760.0)
            .default_height(520.0)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.label(text_dim(
                    "Read-only scan across all configured TV & Movie roots. Imported TV shows automatically mark missing historical episodes as Ignored.",
                    12.5,
                ));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.label(text_semibold("Scope:", 12.5));
                    ui.radio_value(&mut self.scan_scope, ScanScope::Tv, "TV roots");
                    ui.radio_value(&mut self.scan_scope, ScanScope::Movies, "Movie roots");
                    ui.radio_value(&mut self.scan_scope, ScanScope::Both, "Both TV & Movies");
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add_enabled(
                                !self.scan_running && !self.scan_importing,
                                egui::Button::new(
                                    RichText::new(if self.scan_running {
                                        "Scanning…"
                                    } else {
                                        "Scan now"
                                    })
                                    .family(font_semibold())
                                    .color(GOLD_INK),
                                )
                                .fill(GOLD)
                                .rounding(Rounding::same(6.0)),
                            )
                            .clicked()
                        {
                            trigger_scan = true;
                        }
                    });
                });
                if !self.scan_progress_msg.is_empty() {
                    ui.add_space(6.0);
                    ui.label(RichText::new(&self.scan_progress_msg).size(12.0).color(GOLD));
                }
                ui.add_space(8.0);
                divider(ui);
                ui.add_space(8.0);

                if let Some(ref outcome) = self.scan_import_result {
                    let added = outcome.added_shows.len() + outcome.added_movies.len();
                    ui.label(text_bold(
                        format!(
                            "Import finished: {} added · {} skipped · {} failed",
                            added, outcome.skipped, outcome.failed
                        ),
                        15.0,
                    ));
                    ui.add_space(6.0);
                    ScrollArea::vertical().max_height(280.0).show(ui, |ui| {
                        for s in &outcome.added_shows {
                            ui.label(text_dim(format!("TV: {}", s.name), 12.5));
                        }
                        for m in &outcome.added_movies {
                            ui.label(text_dim(format!("Movie: {}", m.title), 12.5));
                        }
                        for err in &outcome.errors {
                            ui.label(RichText::new(err).size(12.0).color(WARN_RED));
                        }
                    });
                } else if let Some(ref mut preview) = self.scan_preview {
                    let sel_cnt = preview
                        .candidates
                        .iter()
                        .filter(|c| c.selected && c.match_id.is_some())
                        .count();
                    let addable_cnt = preview
                        .candidates
                        .iter()
                        .filter(|c| {
                            matches!(c.status, ScanMatchStatus::WillAdd | ScanMatchStatus::Ambiguous)
                        })
                        .count();
                    ui.horizontal(|ui| {
                        ui.label(text_dim(
                            format!(
                                "{} folder(s) scanned · {} matched · {} selected",
                                preview.candidates.len(),
                                addable_cnt,
                                sel_cnt
                            ),
                            12.5,
                        ));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .add_enabled(
                                    sel_cnt > 0 && !self.scan_importing,
                                    egui::Button::new(
                                        RichText::new(format!("Import selected ({})", sel_cnt))
                                            .family(font_semibold())
                                            .color(GOLD_INK),
                                    )
                                    .fill(GOLD)
                                    .rounding(Rounding::same(6.0)),
                                )
                                .clicked()
                            {
                                trigger_import = true;
                            }
                            if small_ghost_btn(ui, "Clear").clicked() {
                                for c in &mut preview.candidates {
                                    c.selected = false;
                                }
                            }
                            if small_soft_btn(ui, "Select all matched").clicked() {
                                for c in &mut preview.candidates {
                                    c.selected = c.match_id.is_some()
                                        && matches!(
                                            c.status,
                                            ScanMatchStatus::WillAdd | ScanMatchStatus::Ambiguous
                                        );
                                }
                            }
                        });
                    });
                    for err in &preview.errors {
                        ui.label(RichText::new(err).size(11.5).color(WARN_RED));
                    }
                    ui.add_space(6.0);
                    ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                        for cand in &mut preview.candidates {
                            ui.horizontal(|ui| {
                                let can_pick = cand.match_id.is_some()
                                    && cand.status != ScanMatchStatus::AlreadyInLibrary;
                                ui.add_enabled(can_pick, egui::Checkbox::without_text(&mut cand.selected));
                                badge(
                                    ui,
                                    if cand.is_movie { "Movie" } else { "TV" },
                                    if cand.is_movie { "info" } else { "gold" },
                                );
                                ui.vertical(|ui| {
                                    ui.label(text_semibold(&cand.folder_name, 12.5));
                                    ui.label(text_mono(&cand.folder_path, 10.5, TEXT_MUTED));
                                });
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let (st_lbl, st_kind) = match cand.status {
                                        ScanMatchStatus::WillAdd => ("Will add", "online"),
                                        ScanMatchStatus::AlreadyInLibrary => ("In library", "ignored"),
                                        ScanMatchStatus::Ambiguous => ("Confirm", "gold"),
                                        ScanMatchStatus::NoMatch => ("No match", "error"),
                                    };
                                    badge(ui, st_lbl, st_kind);
                                    if !cand.alternatives.is_empty() {
                                        let mut cur_id = cand.match_id.unwrap_or(0);
                                        let cur_lbl = cand
                                            .match_name
                                            .clone()
                                            .unwrap_or_else(|| "Select…".into());
                                        egui::ComboBox::from_id_salt(&cand.id)
                                            .width(190.0)
                                            .selected_text(cur_lbl)
                                            .show_ui(ui, |ui| {
                                                for alt in &cand.alternatives {
                                                    let lbl = match alt.year {
                                                        Some(y) => format!("{} ({})", alt.name, y),
                                                        None => alt.name.clone(),
                                                    };
                                                    if ui
                                                        .selectable_value(&mut cur_id, alt.id, lbl)
                                                        .clicked()
                                                    {
                                                        cand.match_id = Some(alt.id);
                                                        cand.match_name = Some(alt.name.clone());
                                                        cand.match_year = alt.year;
                                                    }
                                                }
                                            });
                                    } else if let Some(ref mn) = cand.match_name {
                                        ui.label(text_dim(mn, 12.0));
                                    }
                                });
                            });
                            divider(ui);
                        }
                    });
                } else {
                    ui.label(text_dim(
                        "Click \"Scan now\" to discover untracked shows & movies in your configured library folders.",
                        13.0,
                    ));
                }
            });
        self.scan_modal_open = open;
        if trigger_scan {
            self.start_folder_scan(ctx);
        }
        if trigger_import {
            self.start_folder_scan_import(ctx);
        }
    }
}

impl Drop for NightfeedApp {
    fn drop(&mut self) {
        // Flush the latest in-memory library/settings synchronously on exit
        let _ = save_app_data(&self.data);
        self.mcp.stop();
        self.live_tv.stop();
        self.telegram.stop();
        self.web_portal.stop();
        self.vpn.disconnect();
    }
}

impl eframe::App for NightfeedApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_bg(ctx);
        self.poll_engine(ctx);
        self.poll_services(ctx);
        self.tick_scheduler(ctx);
        self.posters.poll(ctx);
        self.render_sidebar(ctx);

        if !self.live_downloads.is_empty()
            || self.vpn.status().state == VpnConnectionState::Connecting
        {
            ctx.request_repaint_after(std::time::Duration::from_millis(800));
        } else {
            // Wake periodically so startup & scheduled auto-hunt / refresh timers fire even when idle
            ctx.request_repaint_after(std::time::Duration::from_secs(10));
        }

        egui::CentralPanel::default()
            .frame(Frame::none().fill(BG_MAIN).inner_margin(egui::Margin::symmetric(26.0, 22.0)))
            .show(ctx, |ui| {
                match self.tab {
                    Tab::Library => self.render_library(ui),
                    Tab::Calendar => self.render_calendar(ui),
                    Tab::Movies => self.render_movies(ui),
                    Tab::Downloads => self.render_downloads(ui),
                    Tab::Requests => self.render_requests(ui),
                    Tab::Addons => self.render_addons(ui),
                    Tab::LibraryCount => self.render_library_count(ui),
                    Tab::Plex => self.render_plex_control(ui),
                    Tab::LiveTv => self.render_live_tv(ui),
                    Tab::Settings => self.render_settings(ui),
                    Tab::Logs => self.render_logs(ui),
                }
            });

        // Bottom-right floating update cards, VPN kill-switch alerts, and auto-expiring toasts
        self.render_bottom_right_notifications(ctx);

        // Floating modal overlays render cleanly above every screen
        self.render_add_show_modal(ctx);
        self.render_folder_scan_modal(ctx);
        self.render_torrent_search_modal(ctx);
        self.render_epg_picker_modal(ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.flush_state_before_exit();
    }
}
