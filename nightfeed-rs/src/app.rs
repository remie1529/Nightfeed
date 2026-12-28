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
use egui::{Align, Color32, Frame, Layout, RichText, Rounding, ScrollArea, Stroke, Ui, Vec2};
use std::collections::HashSet;
use std::path::PathBuf;
use tokio::runtime::Handle;
use tokio::sync::mpsc;

const GOLD: Color32 = Color32::from_rgb(212, 160, 23);
const BG_MAIN: Color32 = Color32::from_rgb(18, 18, 18);
const BG_SIDEBAR: Color32 = Color32::from_rgb(14, 14, 14);
const BG_CARD: Color32 = Color32::from_rgb(26, 26, 26);
const BORDER: Color32 = Color32::from_rgb(46, 46, 46);
const TEXT_DIM: Color32 = Color32::from_rgb(155, 152, 145);
const OK_GREEN: Color32 = Color32::from_rgb(111, 207, 151);
const WARN_RED: Color32 = Color32::from_rgb(224, 108, 117);
const INFO_BLUE: Color32 = Color32::from_rgb(122, 168, 224);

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

    fn draw_poster(&mut self, ui: &mut Ui, url: Option<&str>, size: Vec2, wide: bool) {
        let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        let painter = ui.painter();
        painter.rect_filled(rect, Rounding::same(4.0), Color32::from_rgb(16, 16, 16));
        if let Some(u) = url.filter(|s| !s.trim().is_empty()) {
            if let Some(tex) = self.posters.get_or_request(ui.ctx(), u, wide) {
                painter.image(
                    tex.id(),
                    rect,
                    egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
                painter.rect_stroke(rect, Rounding::same(4.0), Stroke::new(1.0_f32, BORDER));
                return;
            }
        }
        painter.rect_stroke(rect, Rounding::same(4.0), Stroke::new(1.0_f32, BORDER));
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            if url.is_some() { "…" } else { "No art" },
            egui::FontId::proportional(12.0),
            TEXT_DIM,
        );
    }

    fn render_sidebar(&mut self, ctx: &egui::Context) {
        let vpn_st = self.vpn.status();
        egui::SidePanel::left("nightfeed_nav")
            .exact_width(204.0)
            .frame(
                Frame::none()
                    .fill(BG_SIDEBAR)
                    .inner_margin(egui::Margin::symmetric(14.0, 18.0))
                    .stroke(Stroke::new(1.0_f32, BORDER)),
            )
            .show(ctx, |ui| {
                ui.label(RichText::new("Nightfeed").size(22.0).strong().color(GOLD));
                ui.label(RichText::new("NATIVE RUST BETA").size(10.0).color(TEXT_DIM));
                ui.add_space(16.0);

                let active_dl = self.live_downloads.len();
                let items = [
                    (Tab::Library, format!("Library ({})", self.data.shows.len())),
                    (Tab::Calendar, "Calendar".into()),
                    (Tab::Movies, format!("Movies ({})", self.data.movies.len())),
                    (Tab::Downloads, format!("Downloads ({})", active_dl)),
                    (
                        Tab::Requests,
                        format!("Requests ({})", self.data.telegram_requests.len()),
                    ),
                    (
                        Tab::Addons,
                        format!("Addons ({})", self.installed_addons.len()),
                    ),
                    (
                        Tab::LiveTv,
                        format!("Live TV ({})", self.data.live_tv_lineup.len()),
                    ),
                    (Tab::Settings, "Settings".into()),
                    (Tab::Logs, "Logs".into()),
                ];

                for (tab, label) in items {
                    let active = self.tab == tab;
                    let fill = if active {
                        Color32::from_rgb(42, 35, 18)
                    } else {
                        Color32::TRANSPARENT
                    };
                    let text_col = if active {
                        GOLD
                    } else {
                        Color32::from_rgb(225, 223, 218)
                    };
                    let btn = egui::Button::new(RichText::new(label).size(14.0).color(text_col))
                        .fill(fill)
                        .stroke(if active {
                            Stroke::new(1.0_f32, Color32::from_rgb(95, 74, 24))
                        } else {
                            Stroke::NONE
                        })
                        .min_size(Vec2::new(174.0, 32.0));
                    if ui.add(btn).clicked() {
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
                    ui.add_space(4.0);
                }

                ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
                    ui.label(
                        RichText::new(format!("v{} · pure Rust", APP_VERSION))
                            .size(11.0)
                            .color(TEXT_DIM),
                    );
                    let (vpn_lbl, vpn_col) = match vpn_st.state {
                        VpnConnectionState::Connected => (
                            format!(
                                "VPN: {}",
                                vpn_st.bind_address.as_deref().unwrap_or("Connected")
                            ),
                            OK_GREEN,
                        ),
                        VpnConnectionState::Connecting => ("VPN: Connecting…".into(), GOLD),
                        VpnConnectionState::Error => ("VPN: Error".into(), WARN_RED),
                        VpnConnectionState::Disconnected => {
                            if vpn_st.kill_switch {
                                ("VPN: Kill switch ON".into(), WARN_RED)
                            } else {
                                ("VPN: Off".into(), TEXT_DIM)
                            }
                        }
                    };
                    if ui.button(RichText::new(vpn_lbl).size(11.0).color(vpn_col)).clicked() {
                        self.tab = Tab::Settings;
                    }
                    if let Some(ref info) = self.update_available {
                        if ui
                            .button(RichText::new(format!("Update v{} ready", info.version)).color(GOLD))
                            .clicked()
                        {
                            self.tab = Tab::Settings;
                        }
                    }
                    if let Some(ref ovpn_info) = self.ovpn_available {
                        if vpn_st.openvpn_found {
                            if ui
                                .button(
                                    RichText::new(format!("OpenVPN v{} available", ovpn_info.version))
                                        .size(11.0)
                                        .color(GOLD),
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

    fn render_torrent_search_panel(&mut self, ui: &mut Ui) {
        let Some(ctx_info) = self.torrent_search_ctx.clone() else {
            return;
        };
        let title = match &ctx_info {
            TorrentSearchContext::Episode {
                show,
                season,
                episode,
                ..
            } => format!("Torrents: {} S{:02}E{:02}", show.name, season, episode),
            TorrentSearchContext::Movie { movie } => format!("Torrents: {}", movie.title),
        };

        let mut close_panel = false;
        let mut chosen: Option<SearchResult> = None;

        Frame::none()
            .fill(Color32::from_rgb(22, 22, 28))
            .rounding(Rounding::same(6.0))
            .stroke(Stroke::new(1.0_f32, GOLD))
            .inner_margin(12.0)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&title).strong().color(GOLD));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Close").clicked() {
                            close_panel = true;
                        }
                    });
                });
                ui.add_space(6.0);
                if self.torrent_searching {
                    ui.label(RichText::new("Searching enabled torrent indexers…").color(TEXT_DIM));
                } else if self.torrent_results.is_empty() {
                    ui.label(RichText::new("No matching torrents found.").color(TEXT_DIM));
                } else {
                    ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                        for r in &self.torrent_results {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(r.resolution.as_deref().unwrap_or("—"))
                                        .monospace()
                                        .color(GOLD),
                                );
                                ui.label(RichText::new(&r.title).strong());
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui.small_button("Get").clicked() {
                                        chosen = Some(r.clone());
                                    }
                                    ui.label(
                                        RichText::new(format!(
                                            "{} · {} seeds · {}",
                                            fmt_bytes(r.size),
                                            r.seeders,
                                            r.source
                                        ))
                                        .size(11.0)
                                        .color(TEXT_DIM),
                                    );
                                });
                            });
                            ui.separator();
                        }
                    });
                }
            });
        ui.add_space(10.0);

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
                        // Manual Get pick ignores minSizeMb (matching Electron v2.4.36)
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
            ui.heading(RichText::new("TV Library").size(24.0).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(!self.hunting, egui::Button::new(if self.hunting { "Hunting…" } else { "Auto-hunt" }))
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
                        .color(GOLD),
                    );
                } else if ui.button("Refresh all").clicked() {
                    let ctx = ui.ctx().clone();
                    self.start_refresh_all(&ctx);
                }
            });
        });
        ui.add_space(8.0);

        Frame::none()
            .fill(BG_CARD)
            .rounding(Rounding::same(6.0))
            .stroke(Stroke::new(1.0_f32, BORDER))
            .inner_margin(10.0)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Add show (TVMaze):");
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.tv_search_input)
                            .hint_text("Search TVMaze shows…")
                            .desired_width(280.0),
                    );
                    let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if (ui
                        .button(if self.tv_searching { "Searching…" } else { "Search" })
                        .clicked()
                        || enter)
                        && !self.tv_searching
                    {
                        let ctx = ui.ctx().clone();
                        self.start_tv_search(&ctx);
                    }
                    if !self.tv_search_results.is_empty() && ui.button("Clear").clicked() {
                        self.tv_search_results.clear();
                    }
                });

                if !self.tv_search_results.is_empty() {
                    ui.add_space(6.0);
                    let results = self.tv_search_results.clone();
                    ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                        for r in results {
                            let tracked = self.data.shows.iter().any(|s| s.tmdb_id == r.id);
                            ui.horizontal(|ui| {
                                self.draw_poster(
                                    ui,
                                    r.poster_url.as_deref(),
                                    Vec2::new(36.0, 54.0),
                                    false,
                                );
                                ui.vertical(|ui| {
                                    ui.label(RichText::new(&r.name).strong());
                                    let meta = format!(
                                        "{}{}",
                                        r.first_air_date.as_deref().unwrap_or("—"),
                                        if r.status.is_empty() {
                                            String::new()
                                        } else {
                                            format!(" · {}", r.status)
                                        }
                                    );
                                    ui.label(RichText::new(meta).size(11.0).color(TEXT_DIM));
                                });
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if tracked {
                                        if ui.button("Open").clicked() {
                                            self.selected_show_id = Some(r.id);
                                        }
                                    } else if ui.button("+ Add").clicked() {
                                        let ctx = ui.ctx().clone();
                                        self.fetch_show(&ctx, r.id, true);
                                        self.tv_search_results.clear();
                                    }
                                });
                            });
                            ui.separator();
                        }
                    });
                }
            });

        ui.add_space(10.0);

        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.lib_query)
                    .hint_text("Filter library…")
                    .desired_width(220.0),
            );
            for (f, lbl) in [
                (LibraryFilter::All, "All"),
                (LibraryFilter::Missing, "Missing"),
                (LibraryFilter::Downloaded, "Downloaded"),
                (LibraryFilter::Paused, "Paused"),
            ] {
                if ui.selectable_label(self.lib_filter == f, lbl).clicked() {
                    self.lib_filter = f;
                }
            }
        });
        ui.add_space(10.0);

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
            ui.label(RichText::new("No matching shows in your library.").color(TEXT_DIM));
            return;
        }

        let card_w = 156.0_f32;
        let gap = 14.0_f32;
        let cols = ((ui.available_width() + gap) / (card_w + gap)).floor().max(1.0) as usize;

        ScrollArea::vertical().show(ui, |ui| {
            for row in filtered.chunks(cols) {
                ui.horizontal(|ui| {
                    for show in row {
                        let resp = Frame::none()
                            .fill(BG_CARD)
                            .rounding(Rounding::same(6.0))
                            .stroke(Stroke::new(1.0_f32, BORDER))
                            .inner_margin(8.0)
                            .show(ui, |ui| {
                                ui.set_width(card_w - 16.0);
                                self.draw_poster(
                                    ui,
                                    show.poster_path.as_deref(),
                                    Vec2::new(140.0, 210.0),
                                    false,
                                );
                                ui.add_space(6.0);
                                ui.add(
                                    egui::Label::new(RichText::new(&show.name).strong().size(13.0))
                                        .truncate(),
                                );
                                let missing = show.missing_count();
                                let sub = if show.monitored == Some(false) {
                                    RichText::new("Paused").size(11.0).color(TEXT_DIM)
                                } else if missing > 0 {
                                    RichText::new(format!("{} missing", missing))
                                        .size(11.0)
                                        .color(WARN_RED)
                                } else {
                                    RichText::new(format!("{} episodes", show.downloaded_count()))
                                        .size(11.0)
                                        .color(OK_GREEN)
                                };
                                ui.label(sub);
                            })
                            .response
                            .interact(egui::Sense::click());
                        if resp.clicked() {
                            self.selected_show_id = Some(show.tmdb_id);
                            self.selected_season = show.seasons.last().map(|s| s.season_number);
                        }
                        ui.add_space(6.0);
                    }
                });
                ui.add_space(10.0);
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
        let mut search_ep: Option<(i32, i32, String, bool)> = None;

        ui.horizontal(|ui| {
            if ui.button("← Library").clicked() {
                self.selected_show_id = None;
                self.torrent_search_ctx = None;
            }
            ui.add_space(8.0);
            if ui.button("Refresh metadata").clicked() {
                refresh_clicked = true;
            }
            let paused = show.monitored == Some(false);
            if ui
                .button(if paused { "Resume auto" } else { "Pause auto" })
                .clicked()
            {
                toggle_monitor = true;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button(RichText::new("Remove show").color(WARN_RED)).clicked() {
                    remove_clicked = true;
                }
            });
        });
        ui.add_space(10.0);

        self.render_torrent_search_panel(ui);

        ui.horizontal_top(|ui| {
            self.draw_poster(ui, show.poster_path.as_deref(), Vec2::new(160.0, 240.0), true);
            ui.add_space(14.0);
            ui.vertical(|ui| {
                ui.heading(RichText::new(&show.name).size(24.0).strong());
                ui.label(
                    RichText::new(format!(
                        "{} · {} · {}/{} downloaded",
                        show.first_air_date.as_deref().unwrap_or("—"),
                        if show.status.is_empty() { "Tracked" } else { &show.status },
                        show.downloaded_count(),
                        show.total_episodes()
                    ))
                    .color(TEXT_DIM),
                );
                ui.add_space(8.0);
                ui.label(&show.overview);
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.label("Preferred resolution:");
                    let current = show.preferred_resolution.clone().unwrap_or_default();
                    let mut chosen = current.clone();
                    egui::ComboBox::from_id_salt("show_res")
                        .selected_text(if chosen.is_empty() { "Default" } else { &chosen })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut chosen, String::new(), "Default");
                            ui.selectable_value(&mut chosen, "720p".into(), "720p");
                            ui.selectable_value(&mut chosen, "1080p".into(), "1080p");
                            ui.selectable_value(&mut chosen, "2160p".into(), "2160p");
                        });
                    if chosen != current {
                        new_res = Some(chosen);
                    }
                });
            });
        });

        ui.add_space(14.0);
        ui.horizontal_wrapped(|ui| {
            for s in &show.seasons {
                let active = self.selected_season == Some(s.season_number);
                if ui
                    .selectable_label(active, format!("Season {}", s.season_number))
                    .clicked()
                {
                    self.selected_season = Some(s.season_number);
                }
            }
        });
        ui.separator();

        if let Some(sn) = self.selected_season {
            if let Some(season) = show.seasons.iter().find(|s| s.season_number == sn) {
                ScrollArea::vertical().show(ui, |ui| {
                    for ep in &season.episodes {
                        let is_dl =
                            self.engine
                                .has_episode_activity(show.tmdb_id, ep.season_number, ep.episode_number);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!(
                                    "S{:02}E{:02}",
                                    ep.season_number, ep.episode_number
                                ))
                                .monospace()
                                .color(GOLD),
                            );
                            ui.label(RichText::new(&ep.name).strong());
                            ui.label(
                                RichText::new(ep.air_date.as_deref().unwrap_or("—"))
                                    .size(11.0)
                                    .color(TEXT_DIM),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.small_button("Search").clicked() {
                                    search_ep = Some((
                                        ep.season_number,
                                        ep.episode_number,
                                        ep.name.clone(),
                                        false,
                                    ));
                                }
                                if ui.small_button("Best").clicked() {
                                    search_ep = Some((
                                        ep.season_number,
                                        ep.episode_number,
                                        ep.name.clone(),
                                        true,
                                    ));
                                }
                                if ui.small_button("Ignore").clicked() {
                                    ep_override =
                                        Some((ep.season_number, ep.episode_number, "ignored".into()));
                                }
                                if ui.small_button("Missing").clicked() {
                                    ep_override =
                                        Some((ep.season_number, ep.episode_number, "missing".into()));
                                }
                                let eff_status = if is_dl { "downloading" } else { ep.status.as_str() };
                                let col = match eff_status {
                                    "downloaded" => OK_GREEN,
                                    "missing" => WARN_RED,
                                    "downloading" => GOLD,
                                    "aired" => INFO_BLUE,
                                    _ => TEXT_DIM,
                                };
                                ui.label(RichText::new(eff_status).color(col));
                            });
                        });
                        ui.separator();
                    }
                });
            }
        }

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
            ui.heading(RichText::new("Movies").size(24.0).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(!self.hunting, egui::Button::new(if self.hunting { "Hunting…" } else { "Auto-hunt" }))
                    .clicked()
                {
                    let ctx = ui.ctx().clone();
                    self.start_auto_hunt(&ctx);
                }
            });
        });
        ui.add_space(8.0);

        Frame::none()
            .fill(BG_CARD)
            .rounding(Rounding::same(6.0))
            .stroke(Stroke::new(1.0_f32, BORDER))
            .inner_margin(10.0)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Add movie (IMDb):");
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.movie_search_input)
                            .hint_text("Search IMDb movies…")
                            .desired_width(280.0),
                    );
                    let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if (ui
                        .button(if self.movie_searching { "Searching…" } else { "Search" })
                        .clicked()
                        || enter)
                        && !self.movie_searching
                    {
                        let ctx = ui.ctx().clone();
                        self.start_movie_search(&ctx);
                    }
                    if !self.movie_search_results.is_empty() && ui.button("Clear").clicked() {
                        self.movie_search_results.clear();
                    }
                });

                if !self.movie_search_results.is_empty() {
                    ui.add_space(6.0);
                    let results = self.movie_search_results.clone();
                    ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                        for r in results {
                            let tracked = self.data.movies.iter().any(|m| m.tmdb_id == r.id);
                            ui.horizontal(|ui| {
                                self.draw_poster(
                                    ui,
                                    r.poster_url.as_deref(),
                                    Vec2::new(36.0, 54.0),
                                    false,
                                );
                                ui.vertical(|ui| {
                                    ui.label(RichText::new(&r.title).strong());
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
                                    ui.label(RichText::new(meta).size(11.0).color(TEXT_DIM));
                                });
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if tracked {
                                        if ui.button("Open").clicked() {
                                            self.selected_movie_id = Some(r.id);
                                        }
                                    } else if ui.button("+ Add").clicked() {
                                        let ctx = ui.ctx().clone();
                                        self.fetch_movie(
                                            &ctx,
                                            r.id,
                                            Some(r.title.clone()),
                                            r.poster_url.clone(),
                                            r.release_year,
                                            true,
                                        );
                                        self.movie_search_results.clear();
                                    }
                                });
                            });
                            ui.separator();
                        }
                    });
                }
            });

        ui.add_space(10.0);

        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.movie_query)
                    .hint_text("Filter movies…")
                    .desired_width(220.0),
            );
            for (f, lbl) in [
                (MovieFilter::All, "All"),
                (MovieFilter::Missing, "Missing"),
                (MovieFilter::Downloaded, "Downloaded"),
            ] {
                if ui.selectable_label(self.movie_filter == f, lbl).clicked() {
                    self.movie_filter = f;
                }
            }
        });
        ui.add_space(10.0);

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
            ui.label(RichText::new("No matching movies in your library.").color(TEXT_DIM));
            return;
        }

        let card_w = 156.0_f32;
        let gap = 14.0_f32;
        let cols = ((ui.available_width() + gap) / (card_w + gap)).floor().max(1.0) as usize;

        ScrollArea::vertical().show(ui, |ui| {
            for row in filtered.chunks(cols) {
                ui.horizontal(|ui| {
                    for movie in row {
                        let resp = Frame::none()
                            .fill(BG_CARD)
                            .rounding(Rounding::same(6.0))
                            .stroke(Stroke::new(1.0_f32, BORDER))
                            .inner_margin(8.0)
                            .show(ui, |ui| {
                                ui.set_width(card_w - 16.0);
                                self.draw_poster(
                                    ui,
                                    movie.poster_path.as_deref(),
                                    Vec2::new(140.0, 210.0),
                                    false,
                                );
                                ui.add_space(6.0);
                                ui.add(
                                    egui::Label::new(RichText::new(&movie.title).strong().size(13.0))
                                        .truncate(),
                                );
                                let is_dl = self.engine.has_movie_activity(movie.tmdb_id);
                                let status = if is_dl {
                                    "downloading"
                                } else if movie.status.is_empty() {
                                    "missing"
                                } else {
                                    movie.status.as_str()
                                };
                                let sub = format!(
                                    "{} · {}",
                                    movie
                                        .release_year
                                        .map(|y| y.to_string())
                                        .unwrap_or_else(|| "—".into()),
                                    status
                                );
                                let col = match status {
                                    "downloaded" => OK_GREEN,
                                    "downloading" => GOLD,
                                    _ => TEXT_DIM,
                                };
                                ui.label(RichText::new(sub).size(11.0).color(col));
                            })
                            .response
                            .interact(egui::Sense::click());
                        if resp.clicked() {
                            self.selected_movie_id = Some(movie.tmdb_id);
                        }
                        ui.add_space(6.0);
                    }
                });
                ui.add_space(10.0);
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
        let mut new_res: Option<String> = None;

        ui.horizontal(|ui| {
            if ui.button("← Movies").clicked() {
                self.selected_movie_id = None;
                self.torrent_search_ctx = None;
            }
            if ui.button("Refresh metadata").clicked() {
                refresh_clicked = true;
            }
            if ui
                .add(egui::Button::new(RichText::new("Download best").color(Color32::BLACK)).fill(GOLD))
                .clicked()
            {
                best_clicked = true;
            }
            if ui.button("Search torrents").clicked() {
                search_clicked = true;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button(RichText::new("Remove movie").color(WARN_RED)).clicked() {
                    remove_clicked = true;
                }
            });
        });
        ui.add_space(10.0);

        self.render_torrent_search_panel(ui);

        ui.horizontal_top(|ui| {
            self.draw_poster(ui, movie.poster_path.as_deref(), Vec2::new(180.0, 270.0), true);
            ui.add_space(16.0);
            ui.vertical(|ui| {
                ui.heading(RichText::new(&movie.title).size(24.0).strong());
                ui.label(
                    RichText::new(format!(
                        "{} · {} · status: {}",
                        movie
                            .release_year
                            .map(|y| y.to_string())
                            .unwrap_or_else(|| "—".into()),
                        movie
                            .runtime
                            .map(|r| format!("{} min", r))
                            .unwrap_or_else(|| "—".into()),
                        if movie.status.is_empty() { "missing" } else { &movie.status }
                    ))
                    .color(TEXT_DIM),
                );
                if let Some(ref lp) = movie.local_path {
                    ui.label(RichText::new(lp).monospace().size(11.0).color(OK_GREEN));
                }
                ui.add_space(8.0);
                ui.label(&movie.overview);
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.label("Preferred resolution:");
                    let current = movie.preferred_resolution.clone().unwrap_or_default();
                    let mut chosen = current.clone();
                    egui::ComboBox::from_id_salt("movie_res")
                        .selected_text(if chosen.is_empty() { "Default" } else { &chosen })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut chosen, String::new(), "Default");
                            ui.selectable_value(&mut chosen, "720p".into(), "720p");
                            ui.selectable_value(&mut chosen, "1080p".into(), "1080p");
                            ui.selectable_value(&mut chosen, "2160p".into(), "2160p");
                        });
                    if chosen != current {
                        new_res = Some(chosen);
                    }
                });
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
            ui.heading(RichText::new("Downloads").size(24.0).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(
                        !self.hunting,
                        egui::Button::new(if self.hunting { "Hunting…" } else { "Run Auto-Hunt" }),
                    )
                    .clicked()
                {
                    let ctx = ui.ctx().clone();
                    self.start_auto_hunt(&ctx);
                }
            });
        });
        ui.add_space(6.0);

        if vpn_st.kill_switch {
            Frame::none()
                .fill(Color32::from_rgb(56, 26, 26))
                .rounding(Rounding::same(6.0))
                .stroke(Stroke::new(1.0_f32, WARN_RED))
                .inner_margin(10.0)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(
                                "VPN kill switch is ON — torrents are paused until OpenVPN connects.",
                            )
                            .color(WARN_RED),
                        );
                        if ui.button("Connect VPN").clicked() {
                            self.vpn.connect(self.data.settings.clone());
                        }
                    });
                });
            ui.add_space(8.0);
        }

        if self.live_downloads.is_empty() {
            ui.label(
                RichText::new(
                    "No active downloads. Open any Show or Movie to Search / Download best, or click Run Auto-Hunt.",
                )
                .color(TEXT_DIM),
            );
            return;
        }

        let items = self.live_downloads.clone();
        ScrollArea::vertical().show(ui, |ui| {
            for d in items {
                Frame::none()
                    .fill(BG_CARD)
                    .rounding(Rounding::same(6.0))
                    .stroke(Stroke::new(1.0_f32, BORDER))
                    .inner_margin(10.0)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(&d.name).strong());
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.small_button(RichText::new("Cancel").color(WARN_RED)).clicked() {
                                    self.engine.cancel(&d.id);
                                }
                                if d.status == "paused" {
                                    if ui.small_button("Resume").clicked() {
                                        if self.ensure_vpn_allows_torrents() {
                                            self.engine.resume(&d.id);
                                        }
                                    }
                                } else if d.status == "downloading" && ui.small_button("Pause").clicked() {
                                    self.engine.pause(&d.id);
                                }
                                let col = match d.status.as_str() {
                                    "downloading" => OK_GREEN,
                                    "metadata" => GOLD,
                                    "error" => WARN_RED,
                                    _ => TEXT_DIM,
                                };
                                ui.label(RichText::new(&d.status).color(col));
                            });
                        });
                        ui.add_space(4.0);
                        ui.add(
                            egui::ProgressBar::new(d.progress as f32)
                                .text(format!(
                                    "{:.1}% · ↓ {} · ↑ {} · {} peer(s)",
                                    d.progress * 100.0,
                                    fmt_speed(d.download_speed),
                                    fmt_speed(d.upload_speed),
                                    d.num_peers
                                )),
                        );
                        if let Some(ref err) = d.error {
                            ui.label(RichText::new(err).size(11.0).color(WARN_RED));
                        }
                    });
                ui.add_space(6.0);
            }
        });
    }

    fn render_calendar(&mut self, ui: &mut Ui) {
        let today = Local::now().date_naive();
        let days_from_mon = today.weekday().num_days_from_monday() as i64;
        let week_start =
            today - Duration::days(days_from_mon) + Duration::weeks(self.calendar_week_offset);
        let week_end = week_start + Duration::days(6);

        ui.horizontal(|ui| {
            ui.heading(RichText::new("Calendar").size(24.0).strong());
            ui.add_space(12.0);
            if ui.button("← Prev").clicked() {
                self.calendar_week_offset -= 1;
            }
            if ui.button("Today").clicked() {
                self.calendar_week_offset = 0;
            }
            if ui.button("Next →").clicked() {
                self.calendar_week_offset += 1;
            }
            ui.label(
                RichText::new(format!(
                    "{} – {}",
                    week_start.format("%b %d"),
                    week_end.format("%b %d, %Y")
                ))
                .color(TEXT_DIM),
            );
        });
        ui.add_space(10.0);

        let mut open_show: Option<(i64, i32)> = None;
        let col_w = ((ui.available_width() - 48.0) / 7.0).max(120.0);

        ScrollArea::vertical().show(ui, |ui| {
            ui.horizontal_top(|ui| {
                for offset in 0..7 {
                    let day = week_start + Duration::days(offset);
                    let day_str = day.format("%Y-%m-%d").to_string();
                    let is_today = day == today;
                    Frame::none()
                        .fill(BG_CARD)
                        .rounding(Rounding::same(6.0))
                        .stroke(Stroke::new(1.0_f32, if is_today { GOLD } else { BORDER }))
                        .inner_margin(8.0)
                        .show(ui, |ui| {
                            ui.set_width(col_w - 16.0);
                            ui.set_min_height(360.0);
                            ui.label(
                                RichText::new(day.format("%a %d").to_string())
                                    .strong()
                                    .color(if is_today { GOLD } else { Color32::WHITE }),
                            );
                            ui.separator();
                            let mut count = 0;
                            for show in &self.data.shows {
                                for season in &show.seasons {
                                    for ep in &season.episodes {
                                        if ep.air_date.as_deref() == Some(day_str.as_str()) {
                                            count += 1;
                                            let col = match ep.status.as_str() {
                                                "downloaded" => OK_GREEN,
                                                "missing" => WARN_RED,
                                                _ => INFO_BLUE,
                                            };
                                            let label = format!(
                                                "{}\nS{:02}E{:02} · {}",
                                                show.name,
                                                ep.season_number,
                                                ep.episode_number,
                                                ep.name
                                            );
                                            if ui
                                                .add(
                                                    egui::Button::new(
                                                        RichText::new(label).size(11.0).color(col),
                                                    )
                                                    .fill(Color32::from_rgb(20, 20, 20))
                                                    .min_size(Vec2::new(col_w - 22.0, 0.0)),
                                                )
                                                .clicked()
                                            {
                                                open_show = Some((show.tmdb_id, ep.season_number));
                                            }
                                            ui.add_space(4.0);
                                        }
                                    }
                                }
                            }
                            if count == 0 {
                                ui.label(RichText::new("—").color(TEXT_DIM));
                            }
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
            ui.heading(RichText::new("Requests").size(24.0).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Configure in Settings").clicked() {
                    self.tab = Tab::Settings;
                }
            });
        });
        ui.add_space(8.0);

        // Live Telegram & Web Portal status cards
        ui.columns(2, |cols| {
            Frame::none()
                .fill(BG_CARD)
                .rounding(Rounding::same(6.0))
                .stroke(Stroke::new(1.0_f32, BORDER))
                .inner_margin(10.0)
                .show(&mut cols[0], |ui| {
                    ui.label(RichText::new("TELEGRAM BOT").strong().color(GOLD));
                    let (st_txt, st_col) = if tg_st.polling {
                        ("Polling active", OK_GREEN)
                    } else if tg_st.enabled {
                        ("Enabled (check token)", WARN_RED)
                    } else {
                        ("Disabled", TEXT_DIM)
                    };
                    ui.label(RichText::new(st_txt).color(st_col));
                    ui.label(
                        RichText::new(format!(
                            "Admin chats: {} · Request chats: {}",
                            tg_st.admin_chat_id_count, tg_st.request_chat_id_count
                        ))
                        .size(11.0)
                        .color(TEXT_DIM),
                    );
                    if let Some(ref err) = tg_st.last_error {
                        ui.label(RichText::new(err).size(11.0).color(WARN_RED));
                    }
                    ui.add_space(4.0);
                    if ui
                        .add_enabled(
                            !self.tg_testing,
                            egui::Button::new(if self.tg_testing {
                                "Sending…"
                            } else {
                                "Send test message"
                            }),
                        )
                        .clicked()
                    {
                        let ctx = ui.ctx().clone();
                        self.test_telegram(&ctx);
                    }
                });

            Frame::none()
                .fill(BG_CARD)
                .rounding(Rounding::same(6.0))
                .stroke(Stroke::new(1.0_f32, BORDER))
                .inner_margin(10.0)
                .show(&mut cols[1], |ui| {
                    ui.label(RichText::new("WEB REQUEST PORTAL").strong().color(GOLD));
                    let (st_txt, st_col) = if portal_st.listening {
                        ("Listening", OK_GREEN)
                    } else if portal_st.enabled {
                        ("Starting / error", WARN_RED)
                    } else {
                        ("Disabled", TEXT_DIM)
                    };
                    ui.label(RichText::new(st_txt).color(st_col));
                    if let Some(ref err) = portal_st.last_error {
                        ui.label(RichText::new(err).size(11.0).color(WARN_RED));
                    }
                    ui.horizontal_wrapped(|ui| {
                        for url in &portal_st.urls {
                            if ui.small_button(format!("Open {}", url)).clicked() {
                                let _ = open::that(url);
                            }
                        }
                    });
                    ui.label(
                        RichText::new(if portal_st.password_set {
                            "Admin password: set (scrypt)"
                        } else {
                            "Admin password: not set yet"
                        })
                        .size(11.0)
                        .color(TEXT_DIM),
                    );
                });
        });

        ui.add_space(12.0);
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
                    .strong()
                    .color(GOLD),
            );
            ui.add_space(6.0);
            if pending.is_empty() {
                ui.label(RichText::new("No pending requests.").color(TEXT_DIM));
            } else {
                for r in &pending {
                    Frame::none()
                        .fill(BG_CARD)
                        .rounding(Rounding::same(6.0))
                        .stroke(Stroke::new(1.0_f32, BORDER))
                        .inner_margin(10.0)
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                let yr = r.year.map(|y| format!(" ({})", y)).unwrap_or_default();
                                ui.label(RichText::new(format!("{}{}", r.title, yr)).strong());
                                ui.label(
                                    RichText::new(format!(
                                        "{} · from {} ({})",
                                        r.media_type,
                                        r.requester_name.as_deref().unwrap_or("User"),
                                        r.source.as_deref().unwrap_or("telegram")
                                    ))
                                    .size(12.0)
                                    .color(TEXT_DIM),
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui
                                        .button(RichText::new("Deny").color(WARN_RED))
                                        .clicked()
                                    {
                                        resolve_action = Some((r.id.clone(), "denied"));
                                    }
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new("Approve").color(Color32::BLACK),
                                            )
                                            .fill(OK_GREEN),
                                        )
                                        .clicked()
                                    {
                                        resolve_action = Some((r.id.clone(), "approved"));
                                    }
                                });
                            });
                        });
                    ui.add_space(4.0);
                }
            }

            ui.add_space(12.0);
            ui.label(
                RichText::new(format!("RECENT HISTORY ({})", resolved.len()))
                    .strong()
                    .color(GOLD),
            );
            ui.add_space(4.0);
            for r in &resolved {
                ui.horizontal(|ui| {
                    let col = match r.status.as_str() {
                        "approved" | "downloaded" => OK_GREEN,
                        "denied" => WARN_RED,
                        _ => TEXT_DIM,
                    };
                    ui.label(RichText::new(&r.title).strong());
                    ui.label(RichText::new(&r.media_type).size(11.0).color(TEXT_DIM));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(&r.status).color(col));
                        ui.label(
                            RichText::new(r.requester_name.as_deref().unwrap_or("User"))
                                .size(11.0)
                                .color(TEXT_DIM),
                        );
                    });
                });
                ui.separator();
            }
        });

        if let Some((id, action)) = resolve_action {
            let ctx = ui.ctx().clone();
            self.resolve_request_by_id(&ctx, &id, action, None);
        }
    }

    fn render_live_tv(&mut self, ui: &mut Ui) {
        let st = self.live_tv.status();
        ui.horizontal(|ui| {
            ui.heading(RichText::new("Live TV").size(24.0).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(
                        !self.livetv_refreshing,
                        egui::Button::new(if self.livetv_refreshing {
                            "Refreshing…"
                        } else {
                            "Refresh lineup & EPG"
                        }),
                    )
                    .clicked()
                {
                    let ctx = ui.ctx().clone();
                    self.refresh_live_tv(&ctx);
                }
                if ui.button("Source & Server Settings").clicked() {
                    self.tab = Tab::Settings;
                }
            });
        });
        ui.add_space(8.0);

        // HDHomeRun server status bar
        Frame::none()
            .fill(BG_CARD)
            .rounding(Rounding::same(6.0))
            .stroke(Stroke::new(1.0_f32, BORDER))
            .inner_margin(10.0)
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let (badge, col) = if st.listening {
                        ("HDHomeRun ONLINE", OK_GREEN)
                    } else if st.enabled {
                        ("Starting / Bind error", WARN_RED)
                    } else {
                        ("Live TV Disabled", TEXT_DIM)
                    };
                    ui.label(RichText::new(badge).strong().color(col));
                    ui.label(
                        RichText::new(format!(
                            "· {}/{} tuners · {}/{} channels enabled · EPG IDs: {} · Encoder: {}",
                            st.tuners_in_use,
                            st.tuners,
                            st.enabled_count,
                            st.channel_count,
                            st.epg_channel_count,
                            st.hw_encoder
                                .as_deref()
                                .unwrap_or(if st.ffmpeg_found { "probing…" } else { "no ffmpeg" })
                        ))
                        .size(12.0)
                        .color(TEXT_DIM),
                    );
                });
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(format!("Tuner: {}", st.tuner_url)).monospace().size(11.0));
                    if ui.small_button("Open").clicked() {
                        let _ = open::that(&st.tuner_url);
                    }
                    ui.label(RichText::new(format!("XMLTV: {}", st.xmltv_url)).monospace().size(11.0));
                    if ui.small_button("Open XMLTV").clicked() {
                        let _ = open::that(&st.xmltv_url);
                    }
                });
                if let Some(ref err) = st.last_error {
                    ui.label(RichText::new(err).size(11.0).color(WARN_RED));
                }
            });

        ui.add_space(8.0);

        // Add Custom Library Channel
        Frame::none()
            .fill(BG_CARD)
            .rounding(Rounding::same(6.0))
            .stroke(Stroke::new(1.0_f32, BORDER))
            .inner_margin(10.0)
            .show(ui, |ui| {
                ui.label(RichText::new("ADD CUSTOM LIBRARY CHANNEL").strong().color(GOLD));
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.new_lib_ch_name)
                            .hint_text("Channel name (e.g. Action Movies 24/7)")
                            .desired_width(220.0),
                    );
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
                    if ui
                        .add(
                            egui::Button::new(RichText::new("Add channel").color(Color32::BLACK))
                                .fill(GOLD),
                        )
                        .clicked()
                    {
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
                });
            });

        ui.add_space(8.0);

        // Filter bar
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.livetv_search)
                    .hint_text("Filter channels by name or group…")
                    .desired_width(260.0),
            );
            ui.checkbox(&mut self.livetv_only_enabled, "Enabled only");
        });
        ui.add_space(6.0);

        let q = self.livetv_search.trim().to_ascii_lowercase();
        let mut changed = false;
        let mut delete_id: Option<String> = None;

        ScrollArea::vertical().show(ui, |ui| {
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
                    ui.label(
                        RichText::new("Showing first 300 matches — narrow the search box to see more.")
                            .color(TEXT_DIM),
                    );
                    break;
                }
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
                    ui.label(RichText::new(&ch.name).strong());
                    let is_lib = live_tv::is_library_channel(ch);
                    if is_lib {
                        ui.label(
                            RichText::new(format!(
                                "Library ({})",
                                ch.library_mode.as_deref().unwrap_or("random-mix")
                            ))
                            .size(11.0)
                            .color(GOLD),
                        );
                    } else if !ch.group.is_empty() {
                        ui.label(RichText::new(&ch.group).size(11.0).color(TEXT_DIM));
                    }
                    if is_lib {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .small_button(RichText::new("Remove").color(WARN_RED))
                                .clicked()
                            {
                                delete_id = Some(ch.id.clone());
                            }
                        });
                    }
                });
                ui.separator();
            }
            if shown == 0 {
                ui.label(RichText::new("No matching channels.").color(TEXT_DIM));
            }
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
            ui.heading(RichText::new("Addons").size(24.0).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Open addons folder").clicked() {
                    let _ = std::fs::create_dir_all(addons::addons_dir());
                    let _ = open::that(addons::addons_dir());
                }
                if ui
                    .add_enabled(
                        !self.addon_catalog_loading,
                        egui::Button::new(if self.addon_catalog_loading {
                            "Loading catalog…"
                        } else {
                            "Load official catalog"
                        }),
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
                if ui.button("Refresh installed").clicked() {
                    self.installed_addons = addons::list_installed_addons();
                    self.addon_settings_cache = addons::read_addon_settings();
                }
            });
        });
        ui.add_space(6.0);
        Frame::none()
            .fill(BG_CARD)
            .rounding(Rounding::same(6.0))
            .stroke(Stroke::new(1.0_f32, BORDER))
            .inner_margin(10.0)
            .show(ui, |ui| {
                ui.label(
                    RichText::new(
                        "Reads and preserves your Electron addons state (%APPDATA%\\Nightfeed\\addons\\). \
                         JavaScript Electron addons remain intact when switching between Stable and Beta.",
                    )
                    .size(12.0)
                    .color(TEXT_DIM),
                );
            });
        ui.add_space(10.0);

        let mut toggle_action: Option<(String, bool)> = None;
        let mut save_addon_settings = false;

        ScrollArea::vertical().show(ui, |ui| {
            ui.label(
                RichText::new(format!("INSTALLED ADDONS ({})", self.installed_addons.len()))
                    .strong()
                    .color(GOLD),
            );
            ui.add_space(4.0);
            if self.installed_addons.is_empty() {
                ui.label(RichText::new("No addons installed in %APPDATA%\\Nightfeed\\addons.").color(TEXT_DIM));
            } else {
                for a in &self.installed_addons {
                    Frame::none()
                        .fill(BG_CARD)
                        .rounding(Rounding::same(6.0))
                        .stroke(Stroke::new(1.0_f32, BORDER))
                        .inner_margin(10.0)
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                let mut en = a.enabled;
                                if ui.checkbox(&mut en, "").changed() {
                                    toggle_action = Some((a.id.clone(), en));
                                }
                                ui.label(RichText::new(&a.name).strong());
                                ui.label(
                                    RichText::new(format!("v{} · {} · {}", a.version, a.author, a.source))
                                        .size(11.0)
                                        .color(TEXT_DIM),
                                );
                            });
                            if !a.description.is_empty() {
                                ui.label(RichText::new(&a.description).size(12.0).color(TEXT_DIM));
                            }
                            if let Some(cfg) = self.addon_settings_cache.get_mut(&a.id) {
                                if !cfg.is_empty() {
                                    ui.add_space(4.0);
                                    let mut keys: Vec<String> = cfg.keys().cloned().collect();
                                    keys.sort();
                                    for k in keys {
                                        if let Some(val) = cfg.get_mut(&k) {
                                            ui.horizontal(|ui| {
                                                ui.label(RichText::new(format!("{}:", k)).size(11.0).color(TEXT_DIM));
                                                if ui.add(egui::TextEdit::singleline(val).desired_width(260.0)).changed() {
                                                    save_addon_settings = true;
                                                }
                                            });
                                        }
                                    }
                                }
                            }
                        });
                    ui.add_space(4.0);
                }
            }

            if !self.addon_catalog.is_empty() {
                ui.add_space(12.0);
                ui.label(
                    RichText::new(format!("OFFICIAL CATALOG ({})", self.addon_catalog.len()))
                        .strong()
                        .color(GOLD),
                );
                ui.add_space(4.0);
                for c in &self.addon_catalog {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&c.name).strong());
                        ui.label(
                            RichText::new(format!("v{} · {}", c.version, c.author))
                                .size(11.0)
                                .color(TEXT_DIM),
                        );
                    });
                    if !c.description.is_empty() {
                        ui.label(RichText::new(&c.description).size(12.0).color(TEXT_DIM));
                    }
                    ui.separator();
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
        ui.horizontal(|ui| {
            ui.heading(RichText::new("Settings").size(24.0).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let save_btn = egui::Button::new(
                    RichText::new(if self.settings_dirty {
                        "Save settings *"
                    } else {
                        "Save settings"
                    })
                    .color(Color32::BLACK),
                )
                .fill(GOLD);
                if ui.add(save_btn).clicked() {
                    self.persist();
                    self.settings_dirty = false;
                    self.set_toast("Settings saved (shared with Electron)", false);
                }
            });
        });
        ui.add_space(10.0);

        ScrollArea::vertical().show(ui, |ui| {
            // Updates & Release Channel
            Frame::none()
                .fill(BG_CARD)
                .rounding(Rounding::same(6.0))
                .stroke(Stroke::new(1.0_f32, BORDER))
                .inner_margin(12.0)
                .show(ui, |ui| {
                    ui.label(RichText::new("UPDATES & RELEASE CHANNEL").strong().color(GOLD));
                    ui.add_space(6.0);
                    ui.label(format!("Running: Nightfeed v{} (Native Rust Beta)", APP_VERSION));
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label("Release channel:");
                        let prev = self.data.settings.update_channel.clone();
                        egui::ComboBox::from_id_salt("update_channel")
                            .selected_text(if self.data.settings.update_channel == "stable" {
                                "Stable (Electron)"
                            } else {
                                "Beta (Native Rust)"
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
                                    "Beta (Native Rust)",
                                );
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
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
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
                            let ctx = ui.ctx().clone();
                            self.check_updates(&ctx);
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
                                let ctx = ui.ctx().clone();
                                self.download_update(&ctx);
                            }
                        }
                        if let Some(ref installer) = self.update_installer_path.clone() {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("Restart & install").color(Color32::BLACK),
                                    )
                                    .fill(GOLD),
                                )
                                .clicked()
                            {
                                if let Err(e) = updater::launch_installer_and_exit(installer) {
                                    self.set_toast(format!("Install launch failed: {}", e), true);
                                }
                            }
                        }
                    });
                    if let Some(ref msg) = self.update_message {
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(msg).color(if self.update_error.is_some() {
                                WARN_RED
                            } else {
                                TEXT_DIM
                            }),
                        );
                    }
                });

            ui.add_space(10.0);

            // OpenVPN Split Tunnel (uses Electron's exact VPN settings!)
            Frame::none()
                .fill(BG_CARD)
                .rounding(Rounding::same(6.0))
                .stroke(Stroke::new(1.0_f32, BORDER))
                .inner_margin(12.0)
                .show(ui, |ui| {
                    ui.label(
                        RichText::new("VPN (OPENVPN TORRENT-ONLY SPLIT TUNNEL)")
                            .strong()
                            .color(GOLD),
                    );
                    ui.add_space(6.0);
                    let col = match vpn_st.state {
                        VpnConnectionState::Connected => OK_GREEN,
                        VpnConnectionState::Connecting => GOLD,
                        VpnConnectionState::Error => WARN_RED,
                        VpnConnectionState::Disconnected => TEXT_DIM,
                    };
                    ui.label(RichText::new(&vpn_st.message).color(col));
                    let ovpn_summary = match (&vpn_st.openvpn_version, &vpn_st.openvpn_path) {
                        (Some(v), Some(p)) => format!("v{} ({})", v, p),
                        (None, Some(p)) => p.clone(),
                        _ => "Not installed".into(),
                    };
                    ui.label(
                        RichText::new(format!(
                            "OpenVPN: {} · Profile: {}",
                            ovpn_summary,
                            vpn_st.config_name.as_deref().unwrap_or("None")
                        ))
                        .size(11.0)
                        .color(TEXT_DIM),
                    );
                    ui.add_space(4.0);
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
                            let ctx = ui.ctx().clone();
                            self.check_openvpn_updates(&ctx);
                        }
                        if ui.button("Re-detect").clicked() {
                            self.vpn.refresh_openvpn_installation();
                            let st = self.vpn.status();
                            let msg = match st.openvpn_version {
                                Some(v) => format!("Detected OpenVPN v{}", v),
                                None if st.openvpn_found => "Detected OpenVPN".into(),
                                None => "OpenVPN not found on this PC".into(),
                            };
                            self.set_toast(msg, !st.openvpn_found);
                        }
                        if let Some(ref info) = self.ovpn_available.clone() {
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
                                    let ctx = ui.ctx().clone();
                                    self.download_openvpn_update(&ctx);
                                }
                            }
                        }
                        if let Some(ref msi) = self.ovpn_installer_path.clone() {
                            let ver_lbl = self
                                .ovpn_available
                                .as_ref()
                                .map(|i| format!("Install OpenVPN v{}", i.version))
                                .unwrap_or_else(|| "Install OpenVPN".into());
                            if ui
                                .add(
                                    egui::Button::new(RichText::new(ver_lbl).color(Color32::BLACK))
                                        .fill(GOLD),
                                )
                                .clicked()
                            {
                                // Disconnect tunnel first so MSI can cleanly replace openvpn.exe
                                if vpn_st.state == VpnConnectionState::Connected
                                    || vpn_st.state == VpnConnectionState::Connecting
                                {
                                    self.vpn.disconnect();
                                }
                                match vpn::launch_openvpn_installer(msi) {
                                    Ok(()) => self.set_toast(
                                        "OpenVPN installer launched — click Re-detect after setup finishes",
                                        false,
                                    ),
                                    Err(e) => self.set_toast(
                                        format!("Could not launch OpenVPN installer: {}", e),
                                        true,
                                    ),
                                }
                            }
                        }
                    });
                    if let Some(ref msg) = self.ovpn_message {
                        ui.label(
                            RichText::new(msg)
                                .size(11.0)
                                .color(if self.ovpn_error.is_some() {
                                    WARN_RED
                                } else if self.ovpn_available.is_some() {
                                    GOLD
                                } else {
                                    OK_GREEN
                                }),
                        );
                    }
                    ui.add_space(6.0);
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
                    ui.horizontal(|ui| {
                        ui.label("Username:");
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut self.data.settings.vpn_username)
                                    .desired_width(180.0),
                            )
                            .changed()
                        {
                            self.settings_dirty = true;
                        }
                        ui.label("Password:");
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut self.data.settings.vpn_password)
                                    .password(true)
                                    .desired_width(180.0),
                            )
                            .changed()
                        {
                            self.settings_dirty = true;
                        }
                    });
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui.button("Import .ovpn…").clicked() {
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
                                    Err(e) => {
                                        self.set_toast(format!("Import failed: {}", e), true);
                                    }
                                }
                            }
                        }
                        if vpn_st.state == VpnConnectionState::Connected
                            || vpn_st.state == VpnConnectionState::Connecting
                        {
                            if ui.button("Disconnect").clicked() {
                                self.vpn.disconnect();
                            }
                        } else if ui.button("Connect VPN").clicked() {
                            self.persist();
                            self.vpn.connect(self.data.settings.clone());
                        }
                    });
                });

            ui.add_space(10.0);

            // Library & Process Folders
            Frame::none()
                .fill(BG_CARD)
                .rounding(Rounding::same(6.0))
                .stroke(Stroke::new(1.0_f32, BORDER))
                .inner_margin(12.0)
                .show(ui, |ui| {
                    ui.label(RichText::new("LIBRARY & DOWNLOAD FOLDERS").strong().color(GOLD));
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label("TV folder:");
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut self.data.settings.library_root)
                                    .desired_width(400.0),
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
                        if ui.button("Browse…").clicked() {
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
                    ui.horizontal(|ui| {
                        ui.label("Movie folder:");
                        if ui
                            .add(
                                egui::TextEdit::singleline(
                                    &mut self.data.settings.movie_library_root,
                                )
                                .desired_width(400.0),
                            )
                            .changed()
                        {
                            if let Some(first) = self.data.settings.movie_library_roots.first_mut() {
                                *first = self.data.settings.movie_library_root.clone();
                            } else {
                                self.data
                                    .settings
                                    .movie_library_roots
                                    .push(self.data.settings.movie_library_root.clone());
                            }
                            self.settings_dirty = true;
                        }
                        if ui.button("Browse…").clicked() {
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
                    ui.horizontal(|ui| {
                        ui.label("Process folder:");
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut self.data.settings.process_folder)
                                    .hint_text("Optional staging folder")
                                    .desired_width(400.0),
                            )
                            .changed()
                        {
                            self.settings_dirty = true;
                        }
                        if ui.button("Browse…").clicked() {
                            if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                                self.data.settings.process_folder =
                                    dir.to_string_lossy().to_string();
                                self.settings_dirty = true;
                            }
                        }
                    });
                });

            ui.add_space(10.0);

            // Quality, Speed Limits & Blocklists
            Frame::none()
                .fill(BG_CARD)
                .rounding(Rounding::same(6.0))
                .stroke(Stroke::new(1.0_f32, BORDER))
                .inner_margin(12.0)
                .show(ui, |ui| {
                    ui.label(
                        RichText::new("QUALITY, MINIMUM FILE SIZES & SPEED LIMITS")
                            .strong()
                            .color(GOLD),
                    );
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label("TV preferred:");
                        let prev = self.data.settings.default_resolution.clone();
                        egui::ComboBox::from_id_salt("tv_pref")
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
                        ui.label("Movie preferred:");
                        let prev_m = self.data.settings.default_movie_resolution.clone();
                        egui::ComboBox::from_id_salt("mov_pref")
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
                    });
                    ui.horizontal(|ui| {
                        ui.label("TV min MB (720 / 1080 / 2160):");
                        if ui.add(egui::DragValue::new(&mut self.data.settings.min_size_mb_tv_720p).speed(10)).changed() {
                            self.settings_dirty = true;
                        }
                        if ui.add(egui::DragValue::new(&mut self.data.settings.min_size_mb_tv_1080p).speed(10)).changed() {
                            self.settings_dirty = true;
                        }
                        if ui.add(egui::DragValue::new(&mut self.data.settings.min_size_mb_tv_2160p).speed(25)).changed() {
                            self.settings_dirty = true;
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Movie min MB (720 / 1080 / 2160):");
                        if ui.add(egui::DragValue::new(&mut self.data.settings.min_size_mb_movie_720p).speed(25)).changed() {
                            self.settings_dirty = true;
                        }
                        if ui.add(egui::DragValue::new(&mut self.data.settings.min_size_mb_movie_1080p).speed(50)).changed() {
                            self.settings_dirty = true;
                        }
                        if ui.add(egui::DragValue::new(&mut self.data.settings.min_size_mb_movie_2160p).speed(100)).changed() {
                            self.settings_dirty = true;
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Min seeders:");
                        if ui.add(egui::DragValue::new(&mut self.data.settings.min_seeders)).changed() {
                            self.settings_dirty = true;
                        }
                        ui.label("Max connections:");
                        if ui.add(egui::DragValue::new(&mut self.data.settings.max_connections).range(10..=120)).changed() {
                            self.settings_dirty = true;
                        }
                        ui.label("DL KB/s (0=∞):");
                        if ui.add(egui::DragValue::new(&mut self.data.settings.max_download_speed_kbps).speed(50)).changed() {
                            self.settings_dirty = true;
                        }
                        ui.label("UL KB/s (0=∞):");
                        if ui.add(egui::DragValue::new(&mut self.data.settings.max_upload_speed_kbps).speed(50)).changed() {
                            self.settings_dirty = true;
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("TV blocklist:");
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut self.data.settings.torrent_block_tv)
                                    .hint_text("e.g. cam, telesync, hardcoded")
                                    .desired_width(240.0),
                            )
                            .changed()
                        {
                            self.settings_dirty = true;
                        }
                        ui.label("Movie blocklist:");
                        if ui
                            .add(
                                egui::TextEdit::singleline(
                                    &mut self.data.settings.torrent_block_movies,
                                )
                                .hint_text("e.g. cam, ts, hdcam")
                                .desired_width(240.0),
                            )
                            .changed()
                        {
                            self.settings_dirty = true;
                        }
                    });
                });

            ui.add_space(10.0);

            // Torrent Indexer Sources (shared directly with Electron's torrentSources!)
            Frame::none()
                .fill(BG_CARD)
                .rounding(Rounding::same(6.0))
                .stroke(Stroke::new(1.0_f32, BORDER))
                .inner_margin(12.0)
                .show(ui, |ui| {
                    ui.label(RichText::new("TORRENT INDEXERS (SHARED WITH ELECTRON)").strong().color(GOLD));
                    ui.add_space(6.0);
                    let src = &mut self.data.settings.torrent_sources;
                    ui.horizontal_wrapped(|ui| {
                        for (flag, name) in [
                            (&mut src.apibay, "Apibay"),
                            (&mut src.knaben, "Knaben"),
                            (&mut src.torrentscsv, "Torrents.csv"),
                            (&mut src.eztv, "EZTV"),
                            (&mut src.yts, "YTS"),
                            (&mut src.solidtorrents, "SolidTorrents"),
                            (&mut src.limetorrents, "LimeTorrents"),
                            (&mut src.nyaa, "Nyaa"),
                            (&mut src.animetosho, "AnimeTosho"),
                            (&mut src.sukebei, "Sukebei"),
                            (&mut src.jackett, "Jackett"),
                        ] {
                            if ui.checkbox(flag, name).changed() {
                                self.settings_dirty = true;
                            }
                        }
                    });
                    if self.data.settings.torrent_sources.jackett {
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label("Jackett URL:");
                            if ui
                                .add(
                                    egui::TextEdit::singleline(&mut self.data.settings.jackett_url)
                                        .desired_width(220.0),
                                )
                                .changed()
                            {
                                self.settings_dirty = true;
                            }
                            ui.label("API key:");
                            if ui
                                .add(
                                    egui::TextEdit::singleline(
                                        &mut self.data.settings.jackett_api_key,
                                    )
                                    .password(true)
                                    .desired_width(200.0),
                                )
                                .changed()
                            {
                                self.settings_dirty = true;
                            }
                        });
                    }
                });

            ui.add_space(10.0);

            // Live TV (HDHomeRun / IPTV / XMLTV)
            Frame::none()
                .fill(BG_CARD)
                .rounding(Rounding::same(6.0))
                .stroke(Stroke::new(1.0_f32, BORDER))
                .inner_margin(12.0)
                .show(ui, |ui| {
                    ui.label(
                        RichText::new("LIVE TV (HDHOMERUN TUNER & IPTV)")
                            .strong()
                            .color(GOLD),
                    );
                    ui.add_space(6.0);
                    if ui
                        .checkbox(
                            &mut self.data.settings.live_tv_enabled,
                            "Enable Live TV HDHomeRun server",
                        )
                        .changed()
                    {
                        self.settings_dirty = true;
                    }
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Port:");
                        if ui
                            .add(egui::DragValue::new(&mut self.data.settings.live_tv_port).range(1024..=65535))
                            .changed()
                        {
                            self.settings_dirty = true;
                        }
                        ui.label("Bind:");
                        let prev_b = self.data.settings.live_tv_bind.clone();
                        egui::ComboBox::from_id_salt("ltv_bind")
                            .selected_text(&self.data.settings.live_tv_bind)
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut self.data.settings.live_tv_bind, "lan".into(), "lan");
                                ui.selectable_value(&mut self.data.settings.live_tv_bind, "localhost".into(), "localhost");
                            });
                        if self.data.settings.live_tv_bind != prev_b {
                            self.settings_dirty = true;
                        }
                        ui.label("Tuners:");
                        if ui
                            .add(egui::DragValue::new(&mut self.data.settings.live_tv_tuners).range(1..=16))
                            .changed()
                        {
                            self.settings_dirty = true;
                        }
                        ui.label("Buffer:");
                        let prev_m = self.data.settings.live_tv_buffer_mode.clone();
                        egui::ComboBox::from_id_salt("ltv_buf")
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
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Source:");
                        let prev_s = self.data.settings.live_tv_source_type.clone();
                        egui::ComboBox::from_id_salt("ltv_src")
                            .selected_text(&self.data.settings.live_tv_source_type)
                            .show_ui(ui, |ui| {
                                for s in ["none", "direct", "m3u", "xtream"] {
                                    ui.selectable_value(&mut self.data.settings.live_tv_source_type, s.into(), s);
                                }
                            });
                        if self.data.settings.live_tv_source_type != prev_s {
                            self.settings_dirty = true;
                        }
                        if ui
                            .checkbox(&mut self.data.settings.live_tv_hide_adult, "Hide adult")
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
                            ui.horizontal(|ui| {
                                ui.label("Stream URL:");
                                if ui.add(egui::TextEdit::singleline(&mut self.data.settings.live_tv_direct_url).desired_width(360.0)).changed() {
                                    self.settings_dirty = true;
                                }
                            });
                        }
                        "m3u" => {
                            ui.horizontal(|ui| {
                                ui.label("M3U URL/path:");
                                if ui.add(egui::TextEdit::singleline(&mut self.data.settings.live_tv_m3u_url).desired_width(360.0)).changed() {
                                    self.settings_dirty = true;
                                }
                            });
                        }
                        "xtream" => {
                            ui.horizontal_wrapped(|ui| {
                                ui.label("Host:");
                                if ui.add(egui::TextEdit::singleline(&mut self.data.settings.live_tv_xtream_host).desired_width(200.0)).changed() {
                                    self.settings_dirty = true;
                                }
                                ui.label("User:");
                                if ui.add(egui::TextEdit::singleline(&mut self.data.settings.live_tv_xtream_username).desired_width(120.0)).changed() {
                                    self.settings_dirty = true;
                                }
                                ui.label("Pass:");
                                if ui.add(egui::TextEdit::singleline(&mut self.data.settings.live_tv_xtream_password).password(true).desired_width(120.0)).changed() {
                                    self.settings_dirty = true;
                                }
                            });
                        }
                        _ => {}
                    }
                    ui.horizontal(|ui| {
                        ui.label("XMLTV URL:");
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut self.data.settings.live_tv_xmltv_url)
                                    .hint_text("Optional (.xml or .xml.gz)")
                                    .desired_width(360.0),
                            )
                            .changed()
                        {
                            self.settings_dirty = true;
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("FFmpeg path:");
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut self.data.settings.live_tv_ffmpeg_path)
                                    .hint_text("Auto-detected if blank")
                                    .desired_width(360.0),
                            )
                            .changed()
                        {
                            self.settings_dirty = true;
                        }
                    });
                });

            ui.add_space(10.0);

            // Telegram Bot
            Frame::none()
                .fill(BG_CARD)
                .rounding(Rounding::same(6.0))
                .stroke(Stroke::new(1.0_f32, BORDER))
                .inner_margin(12.0)
                .show(ui, |ui| {
                    ui.label(RichText::new("TELEGRAM BOT").strong().color(GOLD));
                    ui.add_space(6.0);
                    if ui
                        .checkbox(&mut self.data.settings.telegram_enabled, "Enable Telegram bot polling")
                        .changed()
                    {
                        self.settings_dirty = true;
                    }
                    ui.horizontal(|ui| {
                        ui.label("Bot token:");
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut self.data.settings.telegram_bot_token)
                                    .password(true)
                                    .desired_width(320.0),
                            )
                            .changed()
                        {
                            self.settings_dirty = true;
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Admin chat IDs:");
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut self.data.settings.telegram_admin_chat_ids)
                                    .hint_text("Comma-separated chat IDs")
                                    .desired_width(200.0),
                            )
                            .changed()
                        {
                            self.settings_dirty = true;
                        }
                        ui.label("Request chat IDs:");
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut self.data.settings.telegram_request_chat_ids)
                                    .hint_text("Comma-separated chat IDs")
                                    .desired_width(200.0),
                            )
                            .changed()
                        {
                            self.settings_dirty = true;
                        }
                    });
                    ui.add_space(4.0);
                    if ui
                        .add_enabled(!self.tg_testing, egui::Button::new("Send test message"))
                        .clicked()
                    {
                        let ctx = ui.ctx().clone();
                        self.test_telegram(&ctx);
                    }
                });

            ui.add_space(10.0);

            // Web Request Portal
            Frame::none()
                .fill(BG_CARD)
                .rounding(Rounding::same(6.0))
                .stroke(Stroke::new(1.0_f32, BORDER))
                .inner_margin(12.0)
                .show(ui, |ui| {
                    ui.label(RichText::new("WEB REQUEST PORTAL").strong().color(GOLD));
                    ui.add_space(6.0);
                    if ui
                        .checkbox(&mut self.data.settings.web_portal_enabled, "Enable Web Request Portal")
                        .changed()
                    {
                        self.settings_dirty = true;
                    }
                    ui.horizontal(|ui| {
                        ui.label("Port:");
                        if ui
                            .add(egui::DragValue::new(&mut self.data.settings.web_portal_port).range(1024..=65535))
                            .changed()
                        {
                            self.settings_dirty = true;
                        }
                        ui.label("Bind:");
                        let prev_b = self.data.settings.web_portal_bind.clone();
                        egui::ComboBox::from_id_salt("portal_bind")
                            .selected_text(&self.data.settings.web_portal_bind)
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut self.data.settings.web_portal_bind, "localhost".into(), "localhost");
                                ui.selectable_value(&mut self.data.settings.web_portal_bind, "lan".into(), "lan");
                            });
                        if self.data.settings.web_portal_bind != prev_b {
                            self.settings_dirty = true;
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("New admin password:");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.portal_new_password)
                                .password(true)
                                .hint_text(if self.data.settings.web_portal_admin_password_hash.is_empty() {
                                    "Set admin password…"
                                } else {
                                    "Password set (enter to change)"
                                })
                                .desired_width(220.0),
                        );
                        if ui.button("Set password").clicked() {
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
                    });
                });

            ui.add_space(10.0);

            // FTP Auto-Upload
            Frame::none()
                .fill(BG_CARD)
                .rounding(Rounding::same(6.0))
                .stroke(Stroke::new(1.0_f32, BORDER))
                .inner_margin(12.0)
                .show(ui, |ui| {
                    ui.label(RichText::new("FTP AUTO-UPLOAD").strong().color(GOLD));
                    ui.add_space(6.0);
                    if ui
                        .checkbox(&mut self.data.settings.ftp_enabled, "Upload finished downloads via FTP")
                        .changed()
                    {
                        self.settings_dirty = true;
                    }
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Host:");
                        if ui.add(egui::TextEdit::singleline(&mut self.data.settings.ftp_host).desired_width(180.0)).changed() {
                            self.settings_dirty = true;
                        }
                        ui.label("Port:");
                        if ui.add(egui::DragValue::new(&mut self.data.settings.ftp_port).range(1..=65535)).changed() {
                            self.settings_dirty = true;
                        }
                        ui.label("User:");
                        if ui.add(egui::TextEdit::singleline(&mut self.data.settings.ftp_user).desired_width(120.0)).changed() {
                            self.settings_dirty = true;
                        }
                        ui.label("Password:");
                        if ui.add(egui::TextEdit::singleline(&mut self.data.settings.ftp_password).password(true).desired_width(140.0)).changed() {
                            self.settings_dirty = true;
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Remote base path:");
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut self.data.settings.ftp_remote_base_path)
                                    .hint_text("/media/nightfeed")
                                    .desired_width(260.0),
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
                            let ctx = ui.ctx().clone();
                            self.test_ftp(&ctx);
                        }
                    });
                });

            ui.add_space(10.0);

            // MCP Server (AI Agent Control)
            let mcp_st = self.mcp.status();
            Frame::none()
                .fill(BG_CARD)
                .rounding(Rounding::same(6.0))
                .stroke(Stroke::new(1.0_f32, BORDER))
                .inner_margin(12.0)
                .show(ui, |ui| {
                    ui.label(RichText::new("MCP SERVER (AI AGENT CONTROL)").strong().color(GOLD));
                    ui.add_space(6.0);
                    if ui
                        .checkbox(
                            &mut self.data.settings.mcp_enabled,
                            "Enable localhost MCP HTTP server",
                        )
                        .changed()
                    {
                        self.settings_dirty = true;
                    }
                    ui.horizontal(|ui| {
                        ui.label("Port:");
                        if ui
                            .add(egui::DragValue::new(&mut self.data.settings.mcp_port).range(1024..=65535))
                            .changed()
                        {
                            self.settings_dirty = true;
                        }
                        let (lbl, col) = if mcp_st.running {
                            (format!("Running at {}", mcp_st.url), OK_GREEN)
                        } else if mcp_st.enabled {
                            (
                                mcp_st
                                    .error
                                    .unwrap_or_else(|| "Not listening".into()),
                                WARN_RED,
                            )
                        } else {
                            ("Disabled".into(), TEXT_DIM)
                        };
                        ui.label(RichText::new(lbl).size(11.0).color(col));
                    });
                    ui.horizontal(|ui| {
                        ui.label("Bearer token:");
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut self.data.settings.mcp_token)
                                    .desired_width(300.0),
                            )
                            .changed()
                        {
                            self.settings_dirty = true;
                        }
                        if ui.button("Regenerate").clicked() {
                            self.data.settings.mcp_token = mcp::generate_mcp_token();
                            self.persist();
                            self.set_toast("MCP token regenerated", false);
                        }
                        if ui.button("Copy config").clicked() {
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
                    });
                });

            ui.add_space(10.0);

            // Backup & Shared Store Info
            Frame::none()
                .fill(BG_CARD)
                .rounding(Rounding::same(6.0))
                .stroke(Stroke::new(1.0_f32, BORDER))
                .inner_margin(12.0)
                .show(ui, |ui| {
                    ui.label(RichText::new("BACKUP & SHARED ELECTRON STORE").strong().color(GOLD));
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(format!("Store file: {}", store::store_path().display()))
                            .monospace()
                            .size(11.0)
                            .color(TEXT_DIM),
                    );
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui.button("Export backup JSON…").clicked() {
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
                                    .and_then(|j| {
                                        std::fs::write(&dest, j).map_err(|e| e.to_string())
                                    }) {
                                    Ok(_) => self.set_toast("Backup exported", false),
                                    Err(e) => self.set_toast(format!("Export failed: {}", e), true),
                                }
                            }
                        }
                        if ui.button("Open data folder").clicked() {
                            let _ = open::that(store::app_data_dir());
                        }
                    });
                });
        });
    }

    fn render_logs(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.heading(RichText::new("Activity Log").size(24.0).strong());
            ui.add_space(12.0);
            ui.add(
                egui::TextEdit::singleline(&mut self.log_filter)
                    .hint_text("Filter log lines…")
                    .desired_width(240.0),
            );
            if ui.button("Refresh").clicked() {
                let (p, t) = read_latest_log_tail(400);
                self.log_path = p;
                self.log_text = t;
            }
            if ui.button("Open logs folder").clicked() {
                let _ = open::that(store::logs_dir());
            }
        });
        if let Some(ref p) = self.log_path {
            ui.label(
                RichText::new(p.display().to_string())
                    .monospace()
                    .size(11.0)
                    .color(TEXT_DIM),
            );
        }
        ui.add_space(6.0);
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

        // Keep live download stats & VPN status refreshing smoothly
        if !self.live_downloads.is_empty()
            || self.vpn.status().state == VpnConnectionState::Connecting
        {
            ctx.request_repaint_after(std::time::Duration::from_millis(800));
        }

        egui::CentralPanel::default()
            .frame(Frame::none().fill(BG_MAIN).inner_margin(egui::Margin::same(18.0)))
            .show(ctx, |ui| {
                if let Some((ref msg, is_err)) = self.toast.clone() {
                    Frame::none()
                        .fill(if is_err {
                            Color32::from_rgb(56, 26, 26)
                        } else {
                            Color32::from_rgb(26, 46, 32)
                        })
                        .rounding(Rounding::same(6.0))
                        .inner_margin(8.0)
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(msg)
                                        .color(if is_err { WARN_RED } else { OK_GREEN }),
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui.small_button("✕").clicked() {
                                        self.toast = None;
                                    }
                                });
                            });
                        });
                    ui.add_space(8.0);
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
    }
}
