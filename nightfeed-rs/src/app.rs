use crate::addons::{self, CatalogAddonInfo, InstalledAddonInfo};
use crate::ftp;
use crate::hunt::{self, pick_next_candidate, tried_episode_key, tried_movie_key};
use crate::imdb;
use crate::live_tv::{self, LiveTvManager};
use crate::mcp::{self, McpEvent, McpManager};
use crate::poster_cache::PosterCache;
use crate::search::{self, filter_quality_results, summarize_auto_rejects};
use crate::store::{
    self, append_log, episode_key, find_local_movie, normalize_settings, read_latest_log_tail,
    refresh_show_local_statuses, save_app_data,
};
use crate::telegram::{self, TelegramEvent, TelegramManager};
use crate::theme::{
    badge, badge_colors, card, collapsible_section, danger_btn, divider, draw_nav_icon,
    field_label, filter_pill, font_bold, font_semibold, ghost_btn, humanize_addon_key,
    input_singleline, hero_backdrop_shape, paint_rounded_image, paint_vertical_gradient,
    primary_btn, slim_progress, small_ghost_btn, small_primary_btn, small_soft_btn, soft_btn,
    text_bold, text_dim, text_mono, text_muted, text_semibold, NavIcon, BG_CARD, BG_HOVER,
    BG_INPUT, BG_MAIN, BG_ROW_HOVER, BG_SIDEBAR, BG_TABLE_HEAD, BORDER, BORDER_STRONG,
    BORDER_SUBTLE, GOLD, GOLD_DIM, GOLD_INK, GOLD_SOFT, OK_GREEN, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_SECONDARY, WARN_RED,
};
use crate::torrent_engine::{DownloadTarget, EngineEvent, StartDownloadRequest, TorrentEngine};
use crate::tvmaze;
use crate::types::{
    AppData, DownloadItem, LiveTvChannel, Movie, MovieSearchResult, QualityRules, SearchResult,
    Show, TelegramRequest, TorrentCandidate, TvSearchResult, UpdateInfo, VpnConnectionState,
    APP_VERSION,
};
use crate::updater::{self, UpdateCheckResult};
use crate::vpn::{self, OpenVpnReleaseInfo, OpenVpnUpdateCheck, VpnManager};
use crate::web_portal::{self, PortalEvent, WebPortalManager};
use chrono::{Datelike, Duration, Local, Utc};
use egui::{Align, Color32, Frame, Layout, RichText, Rounding, ScrollArea, Shadow, Stroke, Ui, Vec2};
use std::collections::HashSet;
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

enum BgEvent {
    TvSearchDone(Result<Vec<TvSearchResult>, String>),
    ShowFetched {
        show: Result<Show, String>,
        select_after: bool,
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
    UpdateChecked(Result<UpdateCheckResult, String>),
    UpdateDownloadProgress(u8),
    UpdateDownloaded(Result<PathBuf, String>),
    LiveTvRefreshed(Result<(Vec<LiveTvChannel>, Option<String>), String>),
    TelegramTestDone(Result<(), String>),
    FtpTestDone(Result<String, String>),
    FtpUploadDone(Result<String, String>),
    AddonCatalogLoaded(Result<Vec<CatalogAddonInfo>, String>),
    OpenVpnUpdateChecked(Result<OpenVpnUpdateCheck, String>),
    OpenVpnDownloadProgress(u8),
    OpenVpnDownloaded(Result<PathBuf, String>),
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
    selected_show_id: Option<i64>,
    selected_season: Option<i32>,
    refreshing_all: bool,
    refresh_progress: (usize, usize),

    // Movies state
    movie_filter: MovieFilter,
    movie_query: String,
    movie_search_input: String,
    movie_searching: bool,
    movie_search_results: Vec<MovieSearchResult>,
    selected_movie_id: Option<i64>,

    // Torrent Search Modal state
    torrent_search_ctx: Option<TorrentSearchContext>,
    torrent_searching: bool,
    torrent_results: Vec<SearchResult>,

    // Auto-hunt state
    hunting: bool,

    // Calendar state
    calendar_week_offset: i64,

    // Settings / Updater state
    settings_dirty: bool,
    update_checking: bool,
    update_downloading: bool,
    update_progress: Option<u8>,
    update_available: Option<UpdateInfo>,
    update_installer_path: Option<PathBuf>,
    update_message: Option<String>,
    update_error: Option<String>,

    // OpenVPN update checker state
    ovpn_checking: bool,
    ovpn_downloading: bool,
    ovpn_progress: Option<u8>,
    ovpn_available: Option<OpenVpnReleaseInfo>,
    ovpn_installer_path: Option<PathBuf>,
    ovpn_message: Option<String>,
    ovpn_error: Option<String>,

    // Logs state
    log_path: Option<PathBuf>,
    log_text: String,
    log_filter: String,

    // Milestone 3 UI state (Live TV, Telegram, Portal, FTP)
    livetv_refreshing: bool,
    livetv_search: String,
    livetv_only_enabled: bool,
    new_lib_ch_name: String,
    new_lib_ch_mode: String,
    new_lib_ch_show_id: Option<i64>,
    portal_new_password: String,
    ftp_testing: bool,
    tg_testing: bool,

    // Addons UI state
    installed_addons: Vec<InstalledAddonInfo>,
    addon_catalog: Vec<CatalogAddonInfo>,
    addon_catalog_loading: bool,
    addon_settings_cache: std::collections::HashMap<String, std::collections::HashMap<String, String>>,

    // Toast / Banner
    toast: Option<(String, bool)>,

    // Background channel
    bg_tx: mpsc::UnboundedSender<BgEvent>,
    bg_rx: mpsc::UnboundedReceiver<BgEvent>,
}

impl NightfeedApp {
    pub fn new(rt: Handle) -> Self {
        let mut data = store::load_app_data().unwrap_or_default();
        normalize_settings(&mut data.settings);
        let (log_path, log_text) = read_latest_log_tail(400);
        let (bg_tx, bg_rx) = mpsc::unbounded_channel();
        let (ev_tx, engine_rx) = mpsc::unbounded_channel();
        let (tg_tx, tg_rx) = mpsc::unbounded_channel();
        let (portal_tx, portal_rx) = mpsc::unbounded_channel();
        let (mcp_tx, mcp_rx) = mpsc::unbounded_channel();

        let vpn = VpnManager::new(rt.clone(), &data.settings);
        if data.settings.vpn_enabled {
            vpn.connect(data.settings.clone());
        }
        let engine = TorrentEngine::new(rt.clone(), ev_tx);
        let live_tv = LiveTvManager::new(
            rt.clone(),
            &data.settings,
            data.live_tv_lineup.clone(),
            data.shows.clone(),
            data.movies.clone(),
        );
        let telegram = TelegramManager::new(
            rt.clone(),
            &data.settings,
            data.shows.clone(),
            data.movies.clone(),
            data.telegram_requests.clone(),
            tg_tx,
        );
        let web_portal = WebPortalManager::new(
            rt.clone(),
            &data.settings,
            data.shows.clone(),
            data.movies.clone(),
            data.telegram_requests.clone(),
            portal_tx,
        );
        let mcp = McpManager::new(
            rt.clone(),
            &data.settings,
            data.shows.clone(),
            data.movies.clone(),
            data.telegram_requests.clone(),
            mcp_tx,
        );
        let installed_addons = addons::list_installed_addons();
        let addon_settings_cache = addons::read_addon_settings();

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

        append_log(
            "app",
            &format!(
                "Nightfeed Rust v{} started (shows={}, movies={}, vpn={}, livetv={}, tg={}, portal={})",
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
            data,
            tab: Tab::Library,
            lib_filter: LibraryFilter::All,
            lib_query: String::new(),
            tv_search_input: String::new(),
            tv_searching: false,
            tv_search_results: Vec::new(),
            selected_show_id: None,
            selected_season: None,
            refreshing_all: false,
            refresh_progress: (0, 0),
            movie_filter: MovieFilter::All,
            movie_query: String::new(),
            movie_search_input: String::new(),
            movie_searching: false,
            movie_search_results: Vec::new(),
            selected_movie_id: None,
            torrent_search_ctx: None,
            torrent_searching: false,
            torrent_results: Vec::new(),
            hunting: false,
            calendar_week_offset: 0,
            settings_dirty: false,
            update_checking: false,
            update_downloading: false,
            update_progress: None,
            update_available: None,
            update_installer_path: None,
            update_message: None,
            update_error: None,
            ovpn_checking: false,
            ovpn_downloading: false,
            ovpn_progress: None,
            ovpn_available: None,
            ovpn_installer_path: None,
            ovpn_message: None,
            ovpn_error: None,
            log_path,
            log_text,
            log_filter: String::new(),
            livetv_refreshing: false,
            livetv_search: String::new(),
            livetv_only_enabled: false,
            new_lib_ch_name: String::new(),
            new_lib_ch_mode: "random-mix".into(),
            new_lib_ch_show_id: None,
            portal_new_password: String::new(),
            ftp_testing: false,
            tg_testing: false,
            installed_addons,
            addon_catalog: Vec::new(),
            addon_catalog_loading: false,
            addon_settings_cache,
            toast: None,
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
        if let Err(e) = save_app_data(&self.data) {
            self.toast = Some((format!("Save failed: {}", e), true));
        }
    }

    fn set_toast(&mut self, msg: impl Into<String>, is_err: bool) {
        self.toast = Some((msg.into(), is_err));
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

    fn launch_download_request(&mut self, req: StartDownloadRequest) {
        if !self.ensure_vpn_allows_torrents() {
            return;
        }
        let bind_dev = self.vpn.status().bind_device_name;
        self.engine
            .start_download(req, self.data.settings.clone(), bind_dev);
    }

    fn poll_engine(&mut self, ctx: &egui::Context) {
        if self.vpn.kill_switch_active() {
            self.engine.pause_all_for_kill_switch();
        }
        while let Ok(ev) = self.engine_rx.try_recv() {
            match ev {
                EngineEvent::Updated(list) => {
                    self.live_downloads = list;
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
                EngineEvent::Completed { item, dest_path } => {
                    if item.kind.as_deref() == Some("movie") {
                        if let Some(mid) = item.movie_id {
                            if let Some(m) = self.data.movies.iter_mut().find(|x| x.tmdb_id == mid) {
                                m.status = "downloaded".into();
                                m.local_path = Some(dest_path.clone());
                            }
                        }
                    } else if let Some(s) = self.data.shows.iter_mut().find(|x| x.tmdb_id == item.show_id) {
                        refresh_show_local_statuses(
                            s,
                            &self.data.settings,
                            &self.data.episode_overrides,
                        );
                    }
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
                EngineEvent::Rejected {
                    item,
                    reason,
                    candidates,
                    tried_hashes,
                    target,
                    quality,
                } => {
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
                    let tried_set: HashSet<String> =
                        entry.iter().map(|h| h.to_ascii_lowercase()).collect();
                    let next_tried = entry.clone();
                    self.persist();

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
                BgEvent::ShowFetched { show, select_after } => match show {
                    Ok(mut s) => {
                        if let Some(existing) = self.data.shows.iter().find(|x| x.tmdb_id == s.tmdb_id) {
                            s.preferred_resolution = existing.preferred_resolution.clone();
                            s.library_path = existing.library_path.clone();
                            s.monitored = existing.monitored;
                            s.added_at = existing.added_at.clone();
                        }
                        refresh_show_local_statuses(
                            &mut s,
                            &self.data.settings,
                            &self.data.episode_overrides,
                        );
                        let id = s.tmdb_id;
                        let name = s.name.clone();
                        if let Some(pos) = self.data.shows.iter().position(|x| x.tmdb_id == id) {
                            self.data.shows[pos] = s;
                        } else {
                            self.data.shows.push(s);
                        }
                        self.data
                            .shows
                            .sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
                        self.persist();
                        self.set_toast(format!("Updated show: {}", name), false);
                        if select_after {
                            self.selected_show_id = Some(id);
                            self.selected_season = self
                                .data
                                .shows
                                .iter()
                                .find(|x| x.tmdb_id == id)
                                .and_then(|x| x.seasons.last().map(|se| se.season_number));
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
                    if let Some(mut s) = updated {
                        if let Some(existing) = self.data.shows.iter().find(|x| x.tmdb_id == s.tmdb_id) {
                            s.preferred_resolution = existing.preferred_resolution.clone();
                            s.library_path = existing.library_path.clone();
                            s.monitored = existing.monitored;
                            s.added_at = existing.added_at.clone();
                        }
                        refresh_show_local_statuses(
                            &mut s,
                            &self.data.settings,
                            &self.data.episode_overrides,
                        );
                        if let Some(pos) = self.data.shows.iter().position(|x| x.tmdb_id == s.tmdb_id) {
                            self.data.shows[pos] = s;
                        }
                    }
                }
                BgEvent::RefreshAllDone => {
                    self.refreshing_all = false;
                    self.persist();
                    self.set_toast("Finished refreshing library", false);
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
                BgEvent::HuntPlanned(intents) => {
                    self.hunting = false;
                    if intents.is_empty() {
                        self.set_toast("Auto-hunt complete: no new matching torrents found", false);
                    } else {
                        let count = intents.len();
                        for req in intents {
                            self.launch_download_request(req);
                        }
                        self.set_toast(format!("Auto-hunt started {} download(s)", count), false);
                        self.tab = Tab::Downloads;
                    }
                }
                BgEvent::UpdateChecked(res) => {
                    self.update_checking = false;
                    match res {
                        Ok(UpdateCheckResult::UpToDate {
                            latest_version,
                            channel,
                        }) => {
                            self.update_available = None;
                            self.update_error = None;
                            self.update_message = Some(format!(
                                "Up to date (v{}, {} channel)",
                                latest_version, channel
                            ));
                        }
                        Ok(UpdateCheckResult::Available(info)) => {
                            self.update_error = None;
                            self.update_message = Some(format!(
                                "Version v{} ({}) available — click Download to install",
                                info.version, info.channel
                            ));
                            self.update_available = Some(info);
                        }
                        Err(e) => {
                            self.update_error = Some(e.clone());
                            self.update_message = Some(e);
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
                            self.update_error = None;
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
                                    quality = quality.ignoring_min_size();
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
                                    quality = quality.ignoring_min_size();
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
        if self.hunting {
            return;
        }
        if !self.ensure_vpn_allows_torrents() {
            return;
        }
        self.hunting = true;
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

    fn fetch_show(&mut self, ctx: &egui::Context, maze_id: i64, select_after: bool) {
        let tx = self.bg_tx.clone();
        let c = ctx.clone();
        self.rt.spawn(async move {
            let res = tvmaze::fetch_show_with_episodes(maze_id)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(BgEvent::ShowFetched {
                show: res,
                select_after,
            });
            c.request_repaint();
        });
    }

    fn start_refresh_all(&mut self, ctx: &egui::Context) {
        if self.refreshing_all || self.data.shows.is_empty() {
            return;
        }
        self.refreshing_all = true;
        let ids: Vec<i64> = self.data.shows.iter().map(|s| s.tmdb_id).collect();
        let total = ids.len();
        self.refresh_progress = (0, total);
        let tx = self.bg_tx.clone();
        let c = ctx.clone();
        self.rt.spawn(async move {
            for (idx, id) in ids.into_iter().enumerate() {
                let updated = tvmaze::fetch_show_with_episodes(id).await.ok();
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
            let _ = tx.send(BgEvent::UpdateChecked(res));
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
        self.vpn.refresh_openvpn_installation();
        let installed_ver = self.vpn.status().openvpn_version.clone();
        self.ovpn_checking = true;
        self.ovpn_error = None;
        self.ovpn_message = Some("Checking openvpn.net for latest Windows release…".into());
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
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            if url.is_some() { "…" } else { "No art" },
            egui::FontId::proportional(12.0),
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
                                let (p, t) = read_latest_log_tail(400);
                                self.log_path = p;
                                self.log_text = t;
                            } else if tab == Tab::Addons {
                                self.installed_addons = addons::list_installed_addons();
                                self.addon_settings_cache = addons::read_addon_settings();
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
                    }
                    if let Some(ref info) = self.update_available {
                        ui.add_space(5.0);
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(format!("Update v{} ready", info.version))
                                        .family(font_semibold())
                                        .size(11.5)
                                        .color(GOLD),
                                )
                                .fill(GOLD_SOFT)
                                .stroke(Stroke::new(1.0_f32, GOLD_DIM))
                                .rounding(Rounding::same(7.0))
                                .min_size(Vec2::new(ui.available_width(), 28.0)),
                            )
                            .clicked()
                        {
                            self.tab = Tab::Settings;
                        }
                    }
                    if let Some(ref ovpn_info) = self.ovpn_available {
                        if vpn_st.openvpn_found {
                            ui.add_space(5.0);
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(format!("OpenVPN v{} available", ovpn_info.version))
                                            .family(font_semibold())
                                            .size(11.0)
                                            .color(GOLD),
                                    )
                                    .fill(GOLD_SOFT)
                                    .stroke(Stroke::new(1.0_f32, GOLD_DIM))
                                    .rounding(Rounding::same(7.0))
                                    .min_size(Vec2::new(ui.available_width(), 26.0)),
                                )
                                .clicked()
                            {
                                self.tab = Tab::Settings;
                            }
                        }
                    }
                });
            });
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

        let modal_w = (screen.width() - 96.0).clamp(620.0, 920.0);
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
                                let w_seeds = 58.0_f32;
                                let w_src = 92.0_f32;
                                let w_act = 66.0_f32;
                                let w_title = (inner_w - w_res - w_size - w_seeds - w_src - w_act - gap * 5.0)
                                    .max(180.0);

                                let x_res = 0.0;
                                let x_title = x_res + w_res + gap;
                                let x_size = x_title + w_title + gap;
                                let x_seeds = x_size + w_size + gap;
                                let x_src = x_seeds + w_seeds + gap;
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
                            QualityRules::for_episode(&self.data.settings, Some(&show)).ignoring_min_size();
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
                            QualityRules::for_movie(&self.data.settings, Some(&movie)).ignoring_min_size();
                        self.launch_download_request(StartDownloadRequest {
                            magnet: pick.magnet,
                            target: DownloadTarget::Movie {
                                movie,
                                movie_root: root,
                            },
                            quality,
                            candidates,
                            tried_hashes: Vec::new(),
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
            });
        });
        ui.add_space(12.0);

        let mut tv_do_search = false;
        let mut tv_clear_results = false;
        let mut tv_open_id: Option<i64> = None;
        let mut tv_add_id: Option<i64> = None;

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
                                    tv_add_id = Some(r.id);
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
        if let Some(id) = tv_add_id {
            let ctx = ui.ctx().clone();
            self.fetch_show(&ctx, id, true);
            self.tv_search_results.clear();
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

                        let frame_resp = Frame::none()
                            .fill(BG_CARD)
                            .rounding(Rounding::same(10.0))
                            .stroke(Stroke::new(1.0_f32, BORDER))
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
                                    p_resp
                                })
                                .inner
                            });
                        let card_rect = frame_resp.response.rect;
                        let clicked = frame_resp.inner.clicked()
                            || frame_resp.response.interact(egui::Sense::click()).clicked();
                        let hovered = frame_resp.inner.hovered() || frame_resp.response.hovered();
                        if hovered {
                            ui.painter().rect_stroke(
                                card_rect,
                                Rounding::same(10.0),
                                Stroke::new(1.5_f32, GOLD),
                            );
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        if clicked {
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
        let mut toggle_monitor = false;
        let mut new_res: Option<String> = None;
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

            // Season pills bar + Set all in season dropdown
            ui.horizontal(|ui| {
                ui.horizontal_wrapped(|ui| {
                    for s in &show.seasons {
                        let active = self.selected_season == Some(s.season_number);
                        let s_dl = s.episodes.iter().filter(|e| e.status == "downloaded").count();
                        let label = format!("Season {}  ({}/{})", s.season_number, s_dl, s.episodes.len());
                        if filter_pill(ui, active, &label).clicked() {
                            self.selected_season = Some(s.season_number);
                        }
                    }
                });
                if let Some(sn) = self.selected_season {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let mut bulk_pick = String::new();
                        egui::ComboBox::from_id_salt(format!("season_bulk_{}", sn))
                            .width(154.0)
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
            self.open_episode_torrent_search(&ctx, show, sn, en, title, auto_best);
        }
        if refresh_clicked {
            let ctx = ui.ctx().clone();
            self.fetch_show(&ctx, show_id, true);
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
                        let frame_resp = Frame::none()
                            .fill(BG_CARD)
                            .rounding(Rounding::same(10.0))
                            .stroke(Stroke::new(1.0_f32, BORDER))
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
                                    p_resp
                                })
                                .inner
                            });
                        let card_rect = frame_resp.response.rect;
                        let clicked = frame_resp.inner.clicked()
                            || frame_resp.response.interact(egui::Sense::click()).clicked();
                        let hovered = frame_resp.inner.hovered() || frame_resp.response.hovered();
                        if hovered {
                            ui.painter().rect_stroke(
                                card_rect,
                                Rounding::same(10.0),
                                Stroke::new(1.5_f32, GOLD),
                            );
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        if clicked {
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
                ui.label(text_dim(format!("{} active transfer(s)", self.live_downloads.len()), 13.0));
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
            });
        });
        ui.add_space(12.0);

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
                    ui.label(text_mono(
                        format!(
                            "{:.1}%  ·  Down {}  ·  Up {}  ·  {} peer(s)",
                            d.progress * 100.0,
                            fmt_speed(d.download_speed),
                            fmt_speed(d.upload_speed),
                            d.num_peers
                        ),
                        11.5,
                        TEXT_SECONDARY,
                    ));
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
        let st = self.live_tv.status();
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(text_bold("Live TV", 26.0));
                ui.label(text_dim(
                    "HDHomeRun tuner, XMLTV guide & custom library channels",
                    13.0,
                ));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(
                        !self.livetv_refreshing,
                        egui::Button::new(
                            RichText::new(if self.livetv_refreshing {
                                "Refreshing…"
                            } else {
                                "Refresh lineup & EPG"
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
                    let ctx = ui.ctx().clone();
                    self.refresh_live_tv(&ctx);
                }
                if soft_btn(ui, "Source & Server Settings").clicked() {
                    self.tab = Tab::Settings;
                }
            });
        });
        ui.add_space(12.0);

        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                if st.listening {
                    badge(ui, "HDHomeRun ONLINE", "online");
                } else if st.enabled {
                    badge(ui, "Bind error", "error");
                } else {
                    badge(ui, "Disabled", "ignored");
                }
                ui.label(text_dim(
                    format!(
                        "{}/{} tuners · {}/{} channels enabled · {} EPG IDs · Encoder: {}",
                        st.tuners_in_use,
                        st.tuners,
                        st.enabled_count,
                        st.channel_count,
                        st.epg_channel_count,
                        st.hw_encoder
                            .as_deref()
                            .unwrap_or(if st.ffmpeg_found { "probing…" } else { "no ffmpeg" })
                    ),
                    12.5,
                ));
            });
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(text_muted("Tuner:", 12.0));
                ui.label(text_mono(&st.tuner_url, 12.0, TEXT_PRIMARY));
                if soft_btn(ui, "Open").clicked() {
                    let _ = open::that(&st.tuner_url);
                }
                ui.add_space(12.0);
                ui.label(text_muted("XMLTV:", 12.0));
                ui.label(text_mono(&st.xmltv_url, 12.0, TEXT_PRIMARY));
                if soft_btn(ui, "Open XMLTV").clicked() {
                    let _ = open::that(&st.xmltv_url);
                }
            });
            if let Some(ref err) = st.last_error {
                ui.add_space(4.0);
                ui.label(RichText::new(err).size(12.0).color(WARN_RED));
            }
        });

        ui.add_space(10.0);

        let mut add_lib_ch = false;
        card(ui, |ui| {
            ui.label(
                RichText::new("ADD CUSTOM LIBRARY CHANNEL")
                    .family(font_bold())
                    .size(11.5)
                    .color(GOLD),
            );
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                ui.add(input_singleline(
                    &mut self.new_lib_ch_name,
                    "Channel name (e.g. Action Movies 24/7)",
                    260.0,
                ));
                egui::ComboBox::from_id_salt("lib_ch_mode")
                    .selected_text(&self.new_lib_ch_mode)
                    .show_ui(ui, |ui| {
                        for (val, lbl) in [
                            ("random-mix", "Random mix"),
                            ("random-movies", "Random movies"),
                            ("random-episodes", "Random episodes"),
                            ("latest-mix", "Latest mix"),
                            ("latest-movies", "Latest movies"),
                            ("latest-episodes", "Latest episodes"),
                            ("show", "One show, in order"),
                        ] {
                            ui.selectable_value(&mut self.new_lib_ch_mode, val.into(), lbl);
                        }
                    });
                if self.new_lib_ch_mode == "show" {
                    let sel_name = self
                        .new_lib_ch_show_id
                        .and_then(|id| self.data.shows.iter().find(|s| s.tmdb_id == id))
                        .map(|s| s.name.clone())
                        .unwrap_or_else(|| "Pick show…".into());
                    egui::ComboBox::from_id_salt("lib_ch_show")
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
                if primary_btn(ui, "+ Add channel").clicked() {
                    add_lib_ch = true;
                }
            });
        });

        if add_lib_ch {
            let name = self.new_lib_ch_name.trim().to_string();
            if name.is_empty() {
                self.set_toast("Enter a channel name first", true);
            } else {
                let next_num = self
                    .data
                    .live_tv_lineup
                    .iter()
                    .map(|c| c.number)
                    .max()
                    .unwrap_or(100)
                    + 1;
                let id = format!("lib-{}", Utc::now().timestamp_millis());
                let ch = LiveTvChannel {
                    id: id.clone(),
                    name: name.clone(),
                    number: next_num,
                    group: "Library".into(),
                    logo: String::new(),
                    tvg_id: id.clone(),
                    url: format!("nightfeed://library/{}", id),
                    enabled: true,
                    kind: Some("library".into()),
                    library_mode: Some(self.new_lib_ch_mode.clone()),
                    show_tmdb_id: if self.new_lib_ch_mode == "show" {
                        self.new_lib_ch_show_id
                    } else {
                        None
                    },
                    ..Default::default()
                };
                self.data.live_tv_lineup.insert(0, ch);
                self.new_lib_ch_name.clear();
                self.persist();
                self.set_toast(format!("Added library channel: {}", name), false);
            }
        }

        ui.add_space(12.0);

        ui.horizontal(|ui| {
            ui.add(input_singleline(
                &mut self.livetv_search,
                "Filter channels by name or group…",
                280.0,
            ));
            ui.add_space(6.0);
            ui.checkbox(&mut self.livetv_only_enabled, "Enabled only");
        });
        ui.add_space(10.0);

        let q = self.livetv_search.trim().to_ascii_lowercase();
        let mut changed = false;
        let mut delete_id: Option<String> = None;

        ScrollArea::vertical().show(ui, |ui| {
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
                                    field_label(ui, "On");
                                    ui.add_space(18.0);
                                    field_label(ui, "#");
                                    ui.add_space(40.0);
                                    field_label(ui, "Channel");
                                });
                            });

                        let mut shown = 0usize;
                        for ch in &mut self.data.live_tv_lineup {
                            if self.livetv_only_enabled && !ch.enabled {
                                continue;
                            }
                            if !q.is_empty()
                                && !ch.name.to_ascii_lowercase().contains(&q)
                                && !ch.group.to_ascii_lowercase().contains(&q)
                            {
                                continue;
                            }
                            shown += 1;
                            if shown > 300 {
                                Frame::none()
                                    .inner_margin(egui::Margin::symmetric(16.0, 10.0))
                                    .show(ui, |ui| {
                                        ui.label(text_dim(
                                            "Showing first 300 matches — narrow the filter to see more.",
                                            12.5,
                                        ));
                                    });
                                break;
                            }
                            divider(ui);
                            Frame::none()
                                .inner_margin(egui::Margin::symmetric(16.0, 10.0))
                                .show(ui, |ui| {
                                    ui.set_width((table_w - 32.0).max(100.0));
                                    ui.horizontal(|ui| {
                                        if ui.checkbox(&mut ch.enabled, "").changed() {
                                            changed = true;
                                        }
                                        if ui
                                            .add(egui::DragValue::new(&mut ch.number).range(1..=9999))
                                            .changed()
                                        {
                                            changed = true;
                                        }
                                        ui.add_space(8.0);
                                        ui.label(text_semibold(&ch.name, 13.5));
                                        let is_lib = live_tv::is_library_channel(ch);
                                        if is_lib {
                                            badge(
                                                ui,
                                                &format!(
                                                    "Library · {}",
                                                    ch.library_mode.as_deref().unwrap_or("random-mix")
                                                ),
                                                "library",
                                            );
                                        } else if !ch.group.is_empty() {
                                            badge(ui, &ch.group, "ignored");
                                        }
                                        if is_lib {
                                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                if danger_btn(ui, "Remove").clicked() {
                                                    delete_id = Some(ch.id.clone());
                                                }
                                            });
                                        }
                                    });
                                });
                        }
                        if shown == 0 {
                            Frame::none()
                                .inner_margin(egui::Margin::symmetric(16.0, 16.0))
                                .show(ui, |ui| {
                                    ui.label(text_dim("No matching channels.", 13.0));
                                });
                        }
                    });
                });
        });

        if let Some(did) = delete_id {
            self.data.live_tv_lineup.retain(|c| c.id != did);
            changed = true;
        }
        if changed {
            self.persist();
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

        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(text_bold("Settings", 26.0));
                ui.label(text_dim(
                    "All settings are shared directly with Stable (Electron)",
                    13.0,
                ));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if primary_btn(
                    ui,
                    if self.settings_dirty {
                        "Save settings *"
                    } else {
                        "Save settings"
                    },
                )
                .clicked()
                {
                    self.persist();
                    self.settings_dirty = false;
                    self.set_toast("Settings saved (shared with Electron)", false);
                }
            });
        });
        ui.add_space(12.0);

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
        let ltv_pill = if ltv_st.listening {
            ("Online", "online")
        } else if ltv_st.enabled {
            ("Error", "error")
        } else {
            ("Off", "ignored")
        };
        let tg_pill = if tg_st.polling {
            ("Polling", "online")
        } else if tg_st.enabled {
            ("Check token", "error")
        } else {
            ("Off", "ignored")
        };
        let portal_pill = if portal_st.listening {
            ("Listening", "online")
        } else if portal_st.enabled {
            ("Error", "error")
        } else {
            ("Off", "ignored")
        };
        let ftp_pill = if self.data.settings.ftp_enabled {
            ("Enabled", "online")
        } else {
            ("Off", "ignored")
        };
        let mcp_pill = if mcp_st.running {
            ("Running", "online")
        } else if mcp_st.enabled {
            ("Error", "error")
        } else {
            ("Off", "ignored")
        };
        let upd_pill = if self.update_available.is_some() {
            ("Update ready", "gold")
        } else if self.data.settings.update_channel == "beta" {
            ("Beta · Rust", "gold")
        } else {
            ("Stable · Electron", "info")
        };

        ScrollArea::vertical().show(ui, |ui| {
            // 1. Updates & Release Channel
            collapsible_section(
                ui,
                "sec_updates",
                "UPDATES & RELEASE CHANNEL",
                true,
                Some(upd_pill),
                |ui| {
                    ui.columns(2, |cols| {
                        cols[0].vertical(|ui| {
                            field_label(ui, "App version");
                            ui.label(text_semibold(
                                format!("v{} (Native Rust Beta)", APP_VERSION),
                                14.0,
                            ));
                        });
                        cols[1].vertical(|ui| {
                            field_label(ui, "Release channel");
                            let prev = self.data.settings.update_channel.clone();
                            egui::ComboBox::from_id_salt("update_channel")
                                .width(240.0)
                                .selected_text(if self.data.settings.update_channel == "stable" {
                                    "Stable (Electron)"
                                } else {
                                    "Beta (Native Rust rewrite)"
                                })
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(
                                        &mut self.data.settings.update_channel,
                                        "stable".into(),
                                        "Stable (Electron)",
                                    );
                                    ui.selectable_value(
                                        &mut self.data.settings.update_channel,
                                        "beta".into(),
                                        "Beta (Native Rust rewrite)",
                                    );
                                });
                            if self.data.settings.update_channel != prev {
                                self.settings_dirty = true;
                                self.update_available = None;
                                self.update_installer_path = None;
                                self.update_message = Some(
                                    "Channel changed — click Check for updates to switch builds"
                                        .into(),
                                );
                            }
                        });
                    });
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .add_enabled(
                                !self.update_checking && !self.update_downloading,
                                egui::Button::new(if self.update_checking {
                                    "Checking…"
                                } else {
                                    "Check for updates"
                                }),
                            )
                            .clicked()
                        {
                            do_check_updates = true;
                        }
                        if self.update_available.is_some() && self.update_installer_path.is_none() {
                            if ui
                                .add_enabled(
                                    !self.update_downloading,
                                    egui::Button::new(match self.update_progress {
                                        Some(p) if self.update_downloading => {
                                            format!("Downloading {}%", p)
                                        }
                                        _ => "Download installer".into(),
                                    }),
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
                        ui.label(
                            RichText::new(msg).size(12.5).color(if self.update_error.is_some() {
                                WARN_RED
                            } else {
                                TEXT_SECONDARY
                            }),
                        );
                    }
                },
            );

            ui.add_space(10.0);

            // 2. OpenVPN Split Tunnel + Version Checker
            collapsible_section(
                ui,
                "sec_vpn",
                "VPN (OPENVPN TORRENT-ONLY SPLIT TUNNEL)",
                true,
                Some((vpn_pill.0.as_str(), vpn_pill.1)),
                |ui| {
                    ui.label(text_semibold(&vpn_st.message, 13.5));
                    let ovpn_summary = match (&vpn_st.openvpn_version, &vpn_st.openvpn_path) {
                        (Some(v), Some(p)) => format!("v{} ({})", v, p),
                        (None, Some(p)) => p.clone(),
                        _ => "Not installed".into(),
                    };
                    ui.label(text_dim(
                        format!(
                            "OpenVPN: {} · Profile: {}",
                            ovpn_summary,
                            vpn_st.config_name.as_deref().unwrap_or("None")
                        ),
                        12.0,
                    ));
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .add_enabled(
                                !self.ovpn_checking && !self.ovpn_downloading,
                                egui::Button::new(if self.ovpn_checking {
                                    "Checking OpenVPN…"
                                } else {
                                    "Check OpenVPN update"
                                }),
                            )
                            .clicked()
                        {
                            do_check_ovpn = true;
                        }
                        if soft_btn(ui, "Re-detect").clicked() {
                            do_redetect_ovpn = true;
                        }
                        if let Some(ref info) = self.ovpn_available {
                            if self.ovpn_installer_path.is_none() {
                                let label = match self.ovpn_progress {
                                    Some(p) if self.ovpn_downloading => {
                                        format!("Downloading OpenVPN… {}%", p)
                                    }
                                    _ => format!("Download OpenVPN v{}", info.version),
                                };
                                if ui
                                    .add_enabled(!self.ovpn_downloading, egui::Button::new(label))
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
                                .map(|i| format!("Install OpenVPN v{}", i.version))
                                .unwrap_or_else(|| "Install OpenVPN".into());
                            if primary_btn(ui, &ver_lbl).clicked() {
                                do_install_ovpn = Some(msi.clone());
                            }
                        }
                    });
                    if let Some(ref msg) = self.ovpn_message {
                        ui.label(
                            RichText::new(msg).size(12.0).color(if self.ovpn_error.is_some() {
                                WARN_RED
                            } else if self.ovpn_available.is_some() {
                                GOLD
                            } else {
                                OK_GREEN
                            }),
                        );
                    }
                    divider(ui);
                    if ui
                        .checkbox(
                            &mut self.data.settings.vpn_enabled,
                            "Enable OpenVPN auto-connect on launch",
                        )
                        .changed()
                    {
                        self.settings_dirty = true;
                    }
                    if ui
                        .checkbox(
                            &mut self.data.settings.vpn_require_for_torrents,
                            "Kill switch: require VPN connected for all torrents",
                        )
                        .changed()
                    {
                        self.settings_dirty = true;
                    }
                    ui.columns(2, |cols| {
                        cols[0].vertical(|ui| {
                            field_label(ui, "VPN username");
                            if ui
                                .add(
                                    egui::TextEdit::singleline(&mut self.data.settings.vpn_username)
                                        .margin(egui::Margin::symmetric(10.0, 6.5))
                                        .desired_width(f32::INFINITY),
                                )
                                .changed()
                            {
                                self.settings_dirty = true;
                            }
                        });
                        cols[1].vertical(|ui| {
                            field_label(ui, "VPN password");
                            if ui
                                .add(
                                    egui::TextEdit::singleline(&mut self.data.settings.vpn_password)
                                        .password(true)
                                        .margin(egui::Margin::symmetric(10.0, 6.5))
                                        .desired_width(f32::INFINITY),
                                )
                                .changed()
                            {
                                self.settings_dirty = true;
                            }
                        });
                    });
                    ui.horizontal(|ui| {
                        if soft_btn(ui, "Import .ovpn…").clicked() {
                            do_import_ovpn = true;
                        }
                        if vpn_st.state == VpnConnectionState::Connected
                            || vpn_st.state == VpnConnectionState::Connecting
                        {
                            if danger_btn(ui, "Disconnect").clicked() {
                                do_disconnect_ovpn = true;
                            }
                        } else if primary_btn(ui, "Connect VPN").clicked() {
                            do_connect_ovpn = true;
                        }
                    });
                },
            );

            ui.add_space(10.0);

            // 3. Library & Download Folders
            collapsible_section(
                ui,
                "sec_folders",
                "LIBRARY & DOWNLOAD FOLDERS",
                true,
                None,
                |ui| {
                    field_label(ui, "TV Shows folder");
                    ui.horizontal(|ui| {
                        let w = (ui.available_width() - 96.0).max(160.0);
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut self.data.settings.library_root)
                                    .margin(egui::Margin::symmetric(10.0, 6.5))
                                    .desired_width(w),
                            )
                            .changed()
                        {
                            if let Some(first) = self.data.settings.library_roots.first_mut() {
                                *first = self.data.settings.library_root.clone();
                            } else {
                                self.data
                                    .settings
                                    .library_roots
                                    .push(self.data.settings.library_root.clone());
                            }
                            self.settings_dirty = true;
                        }
                        if soft_btn(ui, "Browse…").clicked() {
                            if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                                let p = dir.to_string_lossy().to_string();
                                self.data.settings.library_root = p.clone();
                                if let Some(first) = self.data.settings.library_roots.first_mut() {
                                    *first = p;
                                } else {
                                    self.data.settings.library_roots.push(p);
                                }
                                self.settings_dirty = true;
                            }
                        }
                    });
                    field_label(ui, "Movies folder");
                    ui.horizontal(|ui| {
                        let w = (ui.available_width() - 96.0).max(160.0);
                        if ui
                            .add(
                                egui::TextEdit::singleline(
                                    &mut self.data.settings.movie_library_root,
                                )
                                .margin(egui::Margin::symmetric(10.0, 6.5))
                                .desired_width(w),
                            )
                            .changed()
                        {
                            if let Some(first) = self.data.settings.movie_library_roots.first_mut()
                            {
                                *first = self.data.settings.movie_library_root.clone();
                            } else {
                                self.data
                                    .settings
                                    .movie_library_roots
                                    .push(self.data.settings.movie_library_root.clone());
                            }
                            self.settings_dirty = true;
                        }
                        if soft_btn(ui, "Browse…").clicked() {
                            if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                                let p = dir.to_string_lossy().to_string();
                                self.data.settings.movie_library_root = p.clone();
                                if let Some(first) =
                                    self.data.settings.movie_library_roots.first_mut()
                                {
                                    *first = p;
                                } else {
                                    self.data.settings.movie_library_roots.push(p);
                                }
                                self.settings_dirty = true;
                            }
                        }
                    });
                    field_label(ui, "Process / staging folder (optional)");
                    ui.horizontal(|ui| {
                        let w = (ui.available_width() - 96.0).max(160.0);
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut self.data.settings.process_folder)
                                    .hint_text("Download, verify, rename, then move to library")
                                    .margin(egui::Margin::symmetric(10.0, 6.5))
                                    .desired_width(w),
                            )
                            .changed()
                        {
                            self.settings_dirty = true;
                        }
                        if soft_btn(ui, "Browse…").clicked() {
                            if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                                self.data.settings.process_folder =
                                    dir.to_string_lossy().to_string();
                                self.settings_dirty = true;
                            }
                        }
                    });
                },
            );

            ui.add_space(10.0);

            // 4. Quality, Minimum File Sizes, Speed Limits & Blocklists
            collapsible_section(
                ui,
                "sec_quality",
                "QUALITY, MINIMUM FILE SIZES & SPEED LIMITS",
                true,
                None,
                |ui| {
                    ui.columns(2, |cols| {
                        cols[0].vertical(|ui| {
                            field_label(ui, "TV preferred resolution");
                            let prev = self.data.settings.default_resolution.clone();
                            egui::ComboBox::from_id_salt("tv_pref")
                                .width(180.0)
                                .selected_text(&self.data.settings.default_resolution)
                                .show_ui(ui, |ui| {
                                    for r in ["720p", "1080p", "2160p"] {
                                        ui.selectable_value(
                                            &mut self.data.settings.default_resolution,
                                            r.into(),
                                            r,
                                        );
                                    }
                                });
                            if self.data.settings.default_resolution != prev {
                                self.settings_dirty = true;
                            }
                            ui.add_space(6.0);
                            field_label(ui, "TV minimum size MB (720p / 1080p / 2160p)");
                            ui.horizontal(|ui| {
                                if ui.add(egui::DragValue::new(&mut self.data.settings.min_size_mb_tv_720p).speed(10).suffix(" MB")).changed() {
                                    self.settings_dirty = true;
                                }
                                if ui.add(egui::DragValue::new(&mut self.data.settings.min_size_mb_tv_1080p).speed(10).suffix(" MB")).changed() {
                                    self.settings_dirty = true;
                                }
                                if ui.add(egui::DragValue::new(&mut self.data.settings.min_size_mb_tv_2160p).speed(25).suffix(" MB")).changed() {
                                    self.settings_dirty = true;
                                }
                            });
                        });
                        cols[1].vertical(|ui| {
                            field_label(ui, "Movie preferred resolution");
                            let prev_m = self.data.settings.default_movie_resolution.clone();
                            egui::ComboBox::from_id_salt("mov_pref")
                                .width(180.0)
                                .selected_text(&self.data.settings.default_movie_resolution)
                                .show_ui(ui, |ui| {
                                    for r in ["720p", "1080p", "2160p"] {
                                        ui.selectable_value(
                                            &mut self.data.settings.default_movie_resolution,
                                            r.into(),
                                            r,
                                        );
                                    }
                                });
                            if self.data.settings.default_movie_resolution != prev_m {
                                self.settings_dirty = true;
                            }
                            ui.add_space(6.0);
                            field_label(ui, "Movie minimum size MB (720p / 1080p / 2160p)");
                            ui.horizontal(|ui| {
                                if ui.add(egui::DragValue::new(&mut self.data.settings.min_size_mb_movie_720p).speed(25).suffix(" MB")).changed() {
                                    self.settings_dirty = true;
                                }
                                if ui.add(egui::DragValue::new(&mut self.data.settings.min_size_mb_movie_1080p).speed(50).suffix(" MB")).changed() {
                                    self.settings_dirty = true;
                                }
                                if ui.add(egui::DragValue::new(&mut self.data.settings.min_size_mb_movie_2160p).speed(100).suffix(" MB")).changed() {
                                    self.settings_dirty = true;
                                }
                            });
                        });
                    });

                    ui.columns(4, |cols| {
                        cols[0].vertical(|ui| {
                            field_label(ui, "Min seeders");
                            if ui.add(egui::DragValue::new(&mut self.data.settings.min_seeders)).changed() {
                                self.settings_dirty = true;
                            }
                        });
                        cols[1].vertical(|ui| {
                            field_label(ui, "Max connections");
                            if ui.add(egui::DragValue::new(&mut self.data.settings.max_connections).range(10..=120)).changed() {
                                self.settings_dirty = true;
                            }
                        });
                        cols[2].vertical(|ui| {
                            field_label(ui, "DL cap KB/s (0=∞)");
                            if ui.add(egui::DragValue::new(&mut self.data.settings.max_download_speed_kbps).speed(50)).changed() {
                                self.settings_dirty = true;
                            }
                        });
                        cols[3].vertical(|ui| {
                            field_label(ui, "UL cap KB/s (0=∞)");
                            if ui.add(egui::DragValue::new(&mut self.data.settings.max_upload_speed_kbps).speed(50)).changed() {
                                self.settings_dirty = true;
                            }
                        });
                    });

                    ui.columns(2, |cols| {
                        cols[0].vertical(|ui| {
                            field_label(ui, "TV blocklist (one phrase per line or comma)");
                            if ui
                                .add(
                                    egui::TextEdit::multiline(&mut self.data.settings.torrent_block_tv)
                                        .desired_rows(3)
                                        .desired_width(f32::INFINITY)
                                        .hint_text("e.g. cam\ntelesync\nhardcoded"),
                                )
                                .changed()
                            {
                                self.settings_dirty = true;
                            }
                        });
                        cols[1].vertical(|ui| {
                            field_label(ui, "Movie blocklist (one phrase per line or comma)");
                            if ui
                                .add(
                                    egui::TextEdit::multiline(
                                        &mut self.data.settings.torrent_block_movies,
                                    )
                                    .desired_rows(3)
                                    .desired_width(f32::INFINITY)
                                    .hint_text("e.g. cam\ncamrip\nhdcam"),
                                )
                                .changed()
                            {
                                self.settings_dirty = true;
                            }
                        });
                    });
                },
            );

            ui.add_space(10.0);

            // 5. Torrent Indexers
            collapsible_section(
                ui,
                "sec_indexers",
                "TORRENT INDEXERS",
                false,
                None,
                |ui| {
                    let src = &mut self.data.settings.torrent_sources;
                    ui.columns(3, |cols| {
                        cols[0].vertical(|ui| {
                            for (flag, name) in [
                                (&mut src.apibay, "Apibay (TPB)"),
                                (&mut src.knaben, "Knaben"),
                                (&mut src.torrentscsv, "Torrents.csv"),
                                (&mut src.eztv, "EZTV"),
                            ] {
                                if ui.checkbox(flag, name).changed() {
                                    self.settings_dirty = true;
                                }
                            }
                        });
                        cols[1].vertical(|ui| {
                            for (flag, name) in [
                                (&mut src.yts, "YTS (Movies)"),
                                (&mut src.solidtorrents, "SolidTorrents"),
                                (&mut src.limetorrents, "LimeTorrents"),
                                (&mut src.nyaa, "Nyaa"),
                            ] {
                                if ui.checkbox(flag, name).changed() {
                                    self.settings_dirty = true;
                                }
                            }
                        });
                        cols[2].vertical(|ui| {
                            for (flag, name) in [
                                (&mut src.animetosho, "AnimeTosho"),
                                (&mut src.sukebei, "Sukebei"),
                                (&mut src.jackett, "Jackett (Torznab)"),
                            ] {
                                if ui.checkbox(flag, name).changed() {
                                    self.settings_dirty = true;
                                }
                            }
                        });
                    });
                    if self.data.settings.torrent_sources.jackett {
                        ui.columns(2, |cols| {
                            cols[0].vertical(|ui| {
                                field_label(ui, "Jackett URL");
                                if ui
                                    .add(
                                        egui::TextEdit::singleline(&mut self.data.settings.jackett_url)
                                            .desired_width(f32::INFINITY),
                                    )
                                    .changed()
                                {
                                    self.settings_dirty = true;
                                }
                            });
                            cols[1].vertical(|ui| {
                                field_label(ui, "Jackett API key");
                                if ui
                                    .add(
                                        egui::TextEdit::singleline(
                                            &mut self.data.settings.jackett_api_key,
                                        )
                                        .password(true)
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

            ui.add_space(10.0);

            // 6. Live TV
            collapsible_section(
                ui,
                "sec_livetv",
                "LIVE TV (HDHOMERUN TUNER & IPTV)",
                false,
                Some(ltv_pill),
                |ui| {
                    if ui
                        .checkbox(
                            &mut self.data.settings.live_tv_enabled,
                            "Enable Live TV HDHomeRun server",
                        )
                        .changed()
                    {
                        self.settings_dirty = true;
                    }
                    ui.columns(4, |cols| {
                        cols[0].vertical(|ui| {
                            field_label(ui, "Port");
                            if ui
                                .add(egui::DragValue::new(&mut self.data.settings.live_tv_port).range(1024..=65535))
                                .changed()
                            {
                                self.settings_dirty = true;
                            }
                        });
                        cols[1].vertical(|ui| {
                            field_label(ui, "Bind");
                            let prev_b = self.data.settings.live_tv_bind.clone();
                            egui::ComboBox::from_id_salt("ltv_bind")
                                .width(120.0)
                                .selected_text(&self.data.settings.live_tv_bind)
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(&mut self.data.settings.live_tv_bind, "lan".into(), "lan");
                                    ui.selectable_value(&mut self.data.settings.live_tv_bind, "localhost".into(), "localhost");
                                });
                            if self.data.settings.live_tv_bind != prev_b {
                                self.settings_dirty = true;
                            }
                        });
                        cols[2].vertical(|ui| {
                            field_label(ui, "Tuners");
                            if ui
                                .add(egui::DragValue::new(&mut self.data.settings.live_tv_tuners).range(1..=16))
                                .changed()
                            {
                                self.settings_dirty = true;
                            }
                        });
                        cols[3].vertical(|ui| {
                            field_label(ui, "Buffer mode");
                            let prev_m = self.data.settings.live_tv_buffer_mode.clone();
                            egui::ComboBox::from_id_salt("ltv_buf")
                                .width(120.0)
                                .selected_text(&self.data.settings.live_tv_buffer_mode)
                                .show_ui(ui, |ui| {
                                    for m in ["memory", "ffmpeg", "off"] {
                                        ui.selectable_value(&mut self.data.settings.live_tv_buffer_mode, m.into(), m);
                                    }
                                });
                            if self.data.settings.live_tv_buffer_mode != prev_m {
                                self.settings_dirty = true;
                            }
                        });
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.label(text_dim("Source:", 13.0));
                        let prev_s = self.data.settings.live_tv_source_type.clone();
                        egui::ComboBox::from_id_salt("ltv_src")
                            .width(130.0)
                            .selected_text(&self.data.settings.live_tv_source_type)
                            .show_ui(ui, |ui| {
                                for s in ["none", "direct", "m3u", "xtream"] {
                                    ui.selectable_value(&mut self.data.settings.live_tv_source_type, s.into(), s);
                                }
                            });
                        if self.data.settings.live_tv_source_type != prev_s {
                            self.settings_dirty = true;
                        }
                        ui.add_space(12.0);
                        if ui
                            .checkbox(&mut self.data.settings.live_tv_hide_adult, "Hide adult channels")
                            .changed()
                        {
                            self.settings_dirty = true;
                        }
                        if ui
                            .checkbox(&mut self.data.settings.live_tv_fake_epg_missing, "Fake EPG when missing")
                            .changed()
                        {
                            self.settings_dirty = true;
                        }
                    });
                    match self.data.settings.live_tv_source_type.as_str() {
                        "direct" => {
                            field_label(ui, "Direct stream URL");
                            if ui.add(egui::TextEdit::singleline(&mut self.data.settings.live_tv_direct_url).desired_width(f32::INFINITY)).changed() {
                                self.settings_dirty = true;
                            }
                        }
                        "m3u" => {
                            field_label(ui, "M3U playlist URL or local file path");
                            if ui.add(egui::TextEdit::singleline(&mut self.data.settings.live_tv_m3u_url).desired_width(f32::INFINITY)).changed() {
                                self.settings_dirty = true;
                            }
                        }
                        "xtream" => {
                            ui.columns(3, |cols| {
                                cols[0].vertical(|ui| {
                                    field_label(ui, "Xtream host");
                                    if ui.add(egui::TextEdit::singleline(&mut self.data.settings.live_tv_xtream_host).desired_width(f32::INFINITY)).changed() {
                                        self.settings_dirty = true;
                                    }
                                });
                                cols[1].vertical(|ui| {
                                    field_label(ui, "Username");
                                    if ui.add(egui::TextEdit::singleline(&mut self.data.settings.live_tv_xtream_username).desired_width(f32::INFINITY)).changed() {
                                        self.settings_dirty = true;
                                    }
                                });
                                cols[2].vertical(|ui| {
                                    field_label(ui, "Password");
                                    if ui.add(egui::TextEdit::singleline(&mut self.data.settings.live_tv_xtream_password).password(true).desired_width(f32::INFINITY)).changed() {
                                        self.settings_dirty = true;
                                    }
                                });
                            });
                        }
                        _ => {}
                    }
                    ui.columns(2, |cols| {
                        cols[0].vertical(|ui| {
                            field_label(ui, "XMLTV URL (optional .xml or .xml.gz)");
                            if ui
                                .add(
                                    egui::TextEdit::singleline(&mut self.data.settings.live_tv_xmltv_url)
                                        .desired_width(f32::INFINITY),
                                )
                                .changed()
                            {
                                self.settings_dirty = true;
                            }
                        });
                        cols[1].vertical(|ui| {
                            field_label(ui, "FFmpeg path (auto-detected if blank)");
                            if ui
                                .add(
                                    egui::TextEdit::singleline(&mut self.data.settings.live_tv_ffmpeg_path)
                                        .desired_width(f32::INFINITY),
                                )
                                .changed()
                            {
                                self.settings_dirty = true;
                            }
                        });
                    });
                },
            );

            ui.add_space(10.0);

            // 7. Telegram Bot
            collapsible_section(
                ui,
                "sec_telegram",
                "TELEGRAM BOT",
                false,
                Some(tg_pill),
                |ui| {
                    if ui
                        .checkbox(&mut self.data.settings.telegram_enabled, "Enable Telegram bot polling")
                        .changed()
                    {
                        self.settings_dirty = true;
                    }
                    field_label(ui, "Bot token");
                    if ui
                        .add(
                            egui::TextEdit::singleline(&mut self.data.settings.telegram_bot_token)
                                .password(true)
                                .desired_width(f32::INFINITY),
                        )
                        .changed()
                    {
                        self.settings_dirty = true;
                    }
                    ui.columns(2, |cols| {
                        cols[0].vertical(|ui| {
                            field_label(ui, "Admin chat IDs");
                            if ui
                                .add(
                                    egui::TextEdit::singleline(&mut self.data.settings.telegram_admin_chat_ids)
                                        .hint_text("Comma-separated chat IDs")
                                        .desired_width(f32::INFINITY),
                                )
                                .changed()
                            {
                                self.settings_dirty = true;
                            }
                        });
                        cols[1].vertical(|ui| {
                            field_label(ui, "Request-only chat IDs");
                            if ui
                                .add(
                                    egui::TextEdit::singleline(&mut self.data.settings.telegram_request_chat_ids)
                                        .hint_text("Comma-separated chat IDs")
                                        .desired_width(f32::INFINITY),
                                )
                                .changed()
                            {
                                self.settings_dirty = true;
                            }
                        });
                    });
                    if ui
                        .add_enabled(!self.tg_testing, egui::Button::new("Send test message"))
                        .clicked()
                    {
                        do_test_tg = true;
                    }
                },
            );

            ui.add_space(10.0);

            // 8. Web Request Portal
            collapsible_section(
                ui,
                "sec_portal",
                "WEB REQUEST PORTAL",
                false,
                Some(portal_pill),
                |ui| {
                    if ui
                        .checkbox(&mut self.data.settings.web_portal_enabled, "Enable Web Request Portal")
                        .changed()
                    {
                        self.settings_dirty = true;
                    }
                    ui.columns(2, |cols| {
                        cols[0].vertical(|ui| {
                            field_label(ui, "Port & Bind");
                            ui.horizontal(|ui| {
                                if ui
                                    .add(egui::DragValue::new(&mut self.data.settings.web_portal_port).range(1024..=65535))
                                    .changed()
                                {
                                    self.settings_dirty = true;
                                }
                                let prev_b = self.data.settings.web_portal_bind.clone();
                                egui::ComboBox::from_id_salt("portal_bind")
                                    .width(120.0)
                                    .selected_text(&self.data.settings.web_portal_bind)
                                    .show_ui(ui, |ui| {
                                        ui.selectable_value(&mut self.data.settings.web_portal_bind, "localhost".into(), "localhost");
                                        ui.selectable_value(&mut self.data.settings.web_portal_bind, "lan".into(), "lan");
                                    });
                                if self.data.settings.web_portal_bind != prev_b {
                                    self.settings_dirty = true;
                                }
                            });
                        });
                        cols[1].vertical(|ui| {
                            field_label(ui, "Admin password (scrypt)");
                            ui.horizontal(|ui| {
                                let w = (ui.available_width() - 115.0).max(120.0);
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.portal_new_password)
                                        .password(true)
                                        .hint_text(if self.data.settings.web_portal_admin_password_hash.is_empty() {
                                            "Set admin password…"
                                        } else {
                                            "Password set (enter to change)"
                                        })
                                        .desired_width(w),
                                );
                                if soft_btn(ui, "Set password").clicked() {
                                    do_set_portal_pw = true;
                                }
                            });
                        });
                    });
                },
            );

            ui.add_space(10.0);

            // 9. FTP Auto-Upload
            collapsible_section(
                ui,
                "sec_ftp",
                "FTP AUTO-UPLOAD",
                false,
                Some(ftp_pill),
                |ui| {
                    if ui
                        .checkbox(&mut self.data.settings.ftp_enabled, "Upload finished downloads via FTP")
                        .changed()
                    {
                        self.settings_dirty = true;
                    }
                    ui.columns(4, |cols| {
                        cols[0].vertical(|ui| {
                            field_label(ui, "Host");
                            if ui.add(egui::TextEdit::singleline(&mut self.data.settings.ftp_host).desired_width(f32::INFINITY)).changed() {
                                self.settings_dirty = true;
                            }
                        });
                        cols[1].vertical(|ui| {
                            field_label(ui, "Port");
                            if ui.add(egui::DragValue::new(&mut self.data.settings.ftp_port).range(1..=65535)).changed() {
                                self.settings_dirty = true;
                            }
                        });
                        cols[2].vertical(|ui| {
                            field_label(ui, "Username");
                            if ui.add(egui::TextEdit::singleline(&mut self.data.settings.ftp_user).desired_width(f32::INFINITY)).changed() {
                                self.settings_dirty = true;
                            }
                        });
                        cols[3].vertical(|ui| {
                            field_label(ui, "Password");
                            if ui.add(egui::TextEdit::singleline(&mut self.data.settings.ftp_password).password(true).desired_width(f32::INFINITY)).changed() {
                                self.settings_dirty = true;
                            }
                        });
                    });
                    field_label(ui, "Remote base path");
                    ui.horizontal(|ui| {
                        let w = (ui.available_width() - 96.0).max(160.0);
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut self.data.settings.ftp_remote_base_path)
                                    .hint_text("/media/nightfeed")
                                    .desired_width(w),
                            )
                            .changed()
                        {
                            self.settings_dirty = true;
                        }
                        if ui
                            .add_enabled(
                                !self.ftp_testing,
                                egui::Button::new(if self.ftp_testing { "Testing…" } else { "Test FTP" }),
                            )
                            .clicked()
                        {
                            do_test_ftp = true;
                        }
                    });
                },
            );

            ui.add_space(10.0);

            // 10. MCP Server
            collapsible_section(
                ui,
                "sec_mcp",
                "MCP SERVER (AI AGENT CONTROL)",
                false,
                Some(mcp_pill),
                |ui| {
                    if ui
                        .checkbox(
                            &mut self.data.settings.mcp_enabled,
                            "Enable localhost MCP HTTP server",
                        )
                        .changed()
                    {
                        self.settings_dirty = true;
                    }
                    ui.columns(2, |cols| {
                        cols[0].vertical(|ui| {
                            field_label(ui, "Port");
                            if ui
                                .add(egui::DragValue::new(&mut self.data.settings.mcp_port).range(1024..=65535))
                                .changed()
                            {
                                self.settings_dirty = true;
                            }
                        });
                        cols[1].vertical(|ui| {
                            field_label(ui, "Bearer token");
                            if ui
                                .add(
                                    egui::TextEdit::singleline(&mut self.data.settings.mcp_token)
                                        .desired_width(f32::INFINITY),
                                )
                                .changed()
                            {
                                self.settings_dirty = true;
                            }
                        });
                    });
                    ui.horizontal(|ui| {
                        if soft_btn(ui, "Copy agent config").clicked() {
                            do_copy_mcp = true;
                        }
                        if soft_btn(ui, "Regenerate token").clicked() {
                            do_regen_mcp = true;
                        }
                    });
                },
            );

            ui.add_space(10.0);

            // 11. Backup & Shared Store Info
            collapsible_section(
                ui,
                "sec_backup",
                "BACKUP & SHARED ELECTRON STORE",
                false,
                None,
                |ui| {
                    field_label(ui, "Store file");
                    ui.label(text_mono(
                        store::store_path().display().to_string(),
                        12.0,
                        TEXT_SECONDARY,
                    ));
                    ui.horizontal(|ui| {
                        if soft_btn(ui, "Export backup JSON…").clicked() {
                            do_export_backup = true;
                        }
                        if soft_btn(ui, "Open data folder").clicked() {
                            let _ = open::that(store::app_data_dir());
                        }
                    });
                },
            );
            ui.add_space(20.0);
        });

        let ctx = ui.ctx().clone();
        if do_check_updates {
            self.check_updates(&ctx);
        }
        if do_download_update {
            self.download_update(&ctx);
        }
        if let Some(installer) = do_install_update {
            if let Err(e) = updater::launch_installer_and_exit(&installer) {
                self.set_toast(format!("Install launch failed: {}", e), true);
            }
        }
        if do_check_ovpn {
            self.check_openvpn_updates(&ctx);
        }
        if do_redetect_ovpn {
            self.vpn.refresh_openvpn_installation();
            let st = self.vpn.status();
            let msg = match st.openvpn_version {
                Some(v) => format!("Detected OpenVPN v{}", v),
                None if st.openvpn_found => "Detected OpenVPN".into(),
                None => "OpenVPN not found on this PC".into(),
            };
            self.set_toast(msg, !st.openvpn_found);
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
            self.vpn.disconnect();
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
    }

    fn render_logs(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(text_bold("Activity Log", 26.0));
                if let Some(ref p) = self.log_path {
                    ui.label(text_mono(p.display().to_string(), 11.5, TEXT_MUTED));
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if soft_btn(ui, "Open folder").clicked() {
                    let _ = open::that(store::logs_dir());
                }
                if soft_btn(ui, "Refresh").clicked() {
                    let (p, t) = read_latest_log_tail(400);
                    self.log_path = p;
                    self.log_text = t;
                }
                ui.add(input_singleline(
                    &mut self.log_filter,
                    "Filter log lines…",
                    240.0,
                ));
            });
        });
        ui.add_space(10.0);
        let q = self.log_filter.trim().to_ascii_lowercase();
        let shown: String = if q.is_empty() {
            self.log_text.clone()
        } else {
            self.log_text
                .lines()
                .filter(|l| l.to_ascii_lowercase().contains(&q))
                .collect::<Vec<_>>()
                .join("\n")
        };
        ScrollArea::both().stick_to_bottom(true).show(ui, |ui| {
            ui.add(
                egui::TextEdit::multiline(&mut shown.as_str())
                    .font(egui::TextStyle::Monospace)
                    .desired_width(f32::INFINITY),
            );
        });
    }
}

impl Drop for NightfeedApp {
    fn drop(&mut self) {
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
        self.posters.poll(ctx);
        self.render_sidebar(ctx);

        if !self.live_downloads.is_empty()
            || self.vpn.status().state == VpnConnectionState::Connecting
        {
            ctx.request_repaint_after(std::time::Duration::from_millis(800));
        }

        egui::CentralPanel::default()
            .frame(Frame::none().fill(BG_MAIN).inner_margin(egui::Margin::symmetric(26.0, 22.0)))
            .show(ctx, |ui| {
                if let Some((ref msg, is_err)) = self.toast.clone() {
                    let w = ui.available_width();
                    let (fg, bg, bdr) = if is_err {
                        (WARN_RED, Color32::from_rgb(42, 21, 23), Color32::from_rgb(92, 43, 47))
                    } else {
                        (OK_GREEN, Color32::from_rgb(20, 38, 26), Color32::from_rgb(40, 82, 54))
                    };
                    Frame::none()
                        .fill(bg)
                        .rounding(Rounding::same(8.0))
                        .stroke(Stroke::new(1.0_f32, bdr))
                        .inner_margin(egui::Margin::symmetric(14.0, 9.0))
                        .show(ui, |ui| {
                            ui.set_width((w - 28.0).max(100.0));
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(msg)
                                        .family(font_semibold())
                                        .size(13.0)
                                        .color(fg),
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ghost_btn(ui, "✕").clicked() {
                                        self.toast = None;
                                    }
                                });
                            });
                        });
                    ui.add_space(10.0);
                }

                match self.tab {
                    Tab::Library => self.render_library(ui),
                    Tab::Calendar => self.render_calendar(ui),
                    Tab::Movies => self.render_movies(ui),
                    Tab::Downloads => self.render_downloads(ui),
                    Tab::Requests => self.render_requests(ui),
                    Tab::Addons => self.render_addons(ui),
                    Tab::LiveTv => self.render_live_tv(ui),
                    Tab::Settings => self.render_settings(ui),
                    Tab::Logs => self.render_logs(ui),
                }
            });

        // Floating modal torrent picker renders cleanly above every screen
        self.render_torrent_search_modal(ctx);
    }
}
