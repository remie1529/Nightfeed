import { app, BrowserWindow, dialog, ipcMain, Menu, nativeImage, net, protocol, shell, type NativeImage } from 'electron';
import fs from 'fs';
import path from 'path';
import { pathToFileURL } from 'url';
import { autoUpdater } from 'electron-updater';
import {
  episodeKey,
  exportBackupData,
  getMovies,
  getSettings,
  getShows,
  getTelegramRequest,
  getTelegramRequests,
  importBackupData,
  removeMovie,
  removeShow,
  appendDownloadHistory,
  getDownloadHistory,
  getLastDailyBriefingDate,
  getDownloads,
  saveDownloads,
  addTriedTorrents,
  getTriedTorrents,
  getTriedTorrentsMap,
  triedEpisodeKey,
  triedMovieKey,
  getEpisodeOverride,
  getEpisodeOverrides,
  getEpisodeResolutions,
  setEpisodeOverride,
  setEpisodeResolution,
  setLastDailyBriefingDate,
  setEpisodeOverridesBulk,
  setSettings,
  upsertMovie,
  upsertShow,
  beginBulkShowWrite,
  upsertShowBulk,
  flushBulkShowWrite,
  persistBulkShowWrite,
  upsertTelegramRequest,
  getLiveTvLineup,
  setLiveTvLineup,
} from './services/store';
import {
  applyLocalStatuses,
  fetchShowDetail,
  ignoreAiredEpisodes,
} from './services/tvmaze';
import {
  extractInfoHash,
  filterQualityResults,
  filterUpgradeResults,
  MIN_AUTO_SEEDERS,
  detectResolution,
  pickAutoDownload,
  pickUpgradeDownload,
  resolutionRank,
  summarizeAutoRejects,
  type QualityRules,
} from './services/search';
import { searchEpisodeTorrents, searchMovieTorrents, destroySearchPool, getSearchPoolInfo } from './services/search-pool';
import { searchShowsMeta, searchMoviesMeta, destroyMetadataPool, getMetadataPoolInfo } from './services/metadata-pool';
import {
  refreshAllViaPool,
  fetchShowsViaPool,
  scanPreviewViaPool,
  destroyLibraryPool,
  getLibraryPoolInfo,
} from './services/library-pool';
import {
  huntShowsViaPool,
  huntMoviesViaPool,
  destroyHuntPool,
  getHuntPoolInfo,
} from './services/hunt-pool';
import {
  toHuntShowDto,
  type HuntDownloadIntent,
  type HuntLogLine,
  type HuntShowDto,
} from './services/hunt-core';
import {
  applyMovieLocalStatus,
  fetchMovieDetail,
  fetchTrailer,
} from './services/imdb';
import { downloadEngine, ensureTorrentEngine, getTorrentEngineInfo, getLastUtilityFailure } from './services/engine-bridge';
import { isIgnorableTorrentSocketError } from './services/engine';
import {
  approveDenyKeyboard,
  escapeHtml,
  normalizeChatIdToken,
  parseChatIds,
  telegramBot,
} from './services/telegram';
import {
  hashWebPortalPassword,
  portalPublicUrls,
  webPortal,
} from './services/web-portal';
import { uploadFinishedFile } from './services/ftp';
import { uploadViaPool, destroyFtpPool } from './services/ftp-pool';
import { writeBackupJsonViaPool, readBackupJsonViaPool, destroyBackupPool } from './services/backup-pool';
import { destroyLiveTvPool } from './services/livetv-pool';
import { destroyTelegramSendPool } from './services/telegram-send-pool';
import { vpnManager } from './services/vpn';
import { ensureFfmpeg, liveTv, withLogoPreviews } from './services/live-tv';
import { nightfeedMcp } from './services/mcp';
import {
  magnetDisplayName,
  matchManualTorrent,
  episodeTitleFromShow,
  pickMovieHit,
  pickShowHit,
  readTorrentFile,
} from './services/manual-torrent';
import {
  applyCrashRestartTask,
  clearSessionLock,
  isCrashWatchdogArg,
  runCrashWatchdog,
  writeSessionLock,
} from './services/crash-watchdog';
import { uniqueRoots, showRootForSeason, getMovieRoot } from './services/paths';
import { ensureTvShowNfo } from './services/nfo';
import { activityLog, summarizeSettingsKeys } from './services/activity-log';
import { startMemorySoftReboot } from './services/memory-restart';
import * as addonHost from './services/addons';
import { ensurePosterCached, resolveNfimgFile } from './services/poster-cache';
import { randomBytes } from 'crypto';
import os from 'os';
import {
  type FolderScanImportItem,
  type FolderScanImportResult,
  type LibraryScanScope,
} from './services/library-scan';
import {
  AddShowPolicy,
  AppSettings,
  CalendarEpisode,
  DEFAULT_TORRENT_SOURCES,
  DownloadItem,
  Episode,
  EpisodeOverrideStatus,
  Movie,
  Resolution,
  SearchResult,
  Show,
  ShowListItem,
  LiveTvChannel,
  TelegramRequest,
  TorrentCandidate,
  UpdateStatus,
  VpnStatus,
} from './types';

if (process.platform === 'win32') {
  // Must match build.appId so the taskbar uses the Nightfeed shortcut icon.
  app.setAppUserModelId('com.tv.manager');
}

protocol.registerSchemesAsPrivileged([
  {
    scheme: 'nfimg',
    privileges: { standard: true, secure: true, supportFetchAPI: true, corsEnabled: true, bypassCSP: true },
  },
  {
    scheme: 'nfaddon',
    privileges: { standard: true, secure: true, supportFetchAPI: true, corsEnabled: true, bypassCSP: true },
  },
]);

let singleInstanceAllowed = true;
if (!isCrashWatchdogArg()) {
  const gotLock = app.requestSingleInstanceLock();
  if (!gotLock) {
    singleInstanceAllowed = false;
    app.quit();
  } else {
    app.on('second-instance', () => {
      if (!mainWindow || mainWindow.isDestroyed()) return;
      if (mainWindow.isMinimized()) mainWindow.restore();
      mainWindow.show();
      mainWindow.focus();
    });
  }
}

process.on('uncaughtException', (err) => {
  if (isIgnorableTorrentSocketError(err)) {
    console.error('[nightfeed] ignored torrent socket exhaustion:', err.message);
    return;
  }
  console.error('[nightfeed] uncaughtException', err);
  try {
    activityLog.error('app', `uncaughtException: ${err?.message || String(err)}`);
  } catch {
    // ignore
  }
});
process.on('unhandledRejection', (reason) => {
  if (isIgnorableTorrentSocketError(reason)) {
    console.error('[nightfeed] ignored torrent socket rejection:', reason);
    return;
  }
  console.error('[nightfeed] unhandledRejection', reason);
  try {
    const msg = reason instanceof Error ? reason.message : String(reason);
    activityLog.error('app', `unhandledRejection: ${msg}`);
  } catch {
    // ignore
  }
});

let mainWindow: BrowserWindow | null = null;
let uiBackendReady = false;

function signalUiReady(): void {
  uiBackendReady = true;
  mainWindow?.webContents.send('app:ready');
}
let refreshTimer: NodeJS.Timeout | null = null;
let autoDownloadRunning = false;
/** Dedupes concurrent manual/scheduled refresh-all runs. */
let refreshAllInFlight: Promise<Show[]> | null = null;
/** Folder scan preview or import still running. */
let libraryScanInFlight = 0;
/** FTP upload or backup read/write still running. */
let fileTransferInFlight = 0;

const updateState: UpdateStatus = {
  checking: false,
  available: false,
  downloaded: false,
  progress: null,
  version: null,
  message: null,
  error: null,
};

function loadWindowIcon(): NativeImage | undefined {
  const candidates = [
    path.join(process.resourcesPath || '', 'icon.ico'),
    path.join(process.resourcesPath || '', 'icon.png'),
    path.join(__dirname, '../build/icon.ico'),
    path.join(__dirname, '../build/icon.png'),
  ];
  for (const c of candidates) {
    try {
      if (!c || !fs.existsSync(c)) continue;
      const img = nativeImage.createFromPath(c);
      if (!img.isEmpty()) return img;
    } catch {
      // ignore
    }
  }
  return undefined;
}

function createWindow() {
  const icon = loadWindowIcon();
  mainWindow = new BrowserWindow({
    width: 1280,
    height: 840,
    minWidth: 960,
    minHeight: 640,
    backgroundColor: '#121212',
    title: 'Nightfeed',
    autoHideMenuBar: true,
    show: false,
    ...(icon ? { icon } : {}),
    webPreferences: {
      preload: path.join(__dirname, 'preload.js'),
      contextIsolation: true,
      nodeIntegration: false,
      sandbox: true,
    },
  });
  if (icon) {
    try {
      mainWindow.setIcon(icon);
    } catch {
      // ignore
    }
  }
  try {
    mainWindow.setMenuBarVisibility(false);
  } catch {
    // ignore
  }

  mainWindow.once('ready-to-show', () => {
    if (mainWindow && !mainWindow.isDestroyed()) mainWindow.show();
  });
  mainWindow.on('closed', () => {
    mainWindow = null;
  });
  mainWindow.webContents.on('did-finish-load', () => {
    if (uiBackendReady && mainWindow && !mainWindow.isDestroyed()) {
      mainWindow.webContents.send('app:ready');
    }
  });
  setTimeout(() => {
    if (mainWindow && !mainWindow.isDestroyed() && !mainWindow.isVisible()) mainWindow.show();
  }, 4000);

  if (process.env.VITE_DEV_SERVER_URL) {
    mainWindow.loadURL(process.env.VITE_DEV_SERVER_URL);
    mainWindow.webContents.openDevTools({ mode: 'detach' });
  } else {
    mainWindow.loadFile(path.join(__dirname, '../dist/index.html'));
  }

  mainWindow.webContents.setWindowOpenHandler(({ url }) => {
    try {
      const parsed = new URL(url);
      if (parsed.protocol === 'http:' || parsed.protocol === 'https:') {
        void shell.openExternal(url);
      }
    } catch {
      // ignore invalid URLs
    }
    return { action: 'deny' };
  });

  mainWindow.webContents.on('will-navigate', (event, navUrl) => {
    try {
      const target = new URL(navUrl);
      if (process.env.VITE_DEV_SERVER_URL) {
        const devOrigin = new URL(process.env.VITE_DEV_SERVER_URL).origin;
        if (target.origin === devOrigin) return;
      } else if (target.protocol === 'file:') {
        return;
      }
    } catch {
      // fall through and block
    }
    event.preventDefault();
  });
}

/** Strip heavy fields from progress IPC so the renderer stays light. */
function slimDownloadsForUi(items: DownloadItem[]): DownloadItem[] {
  return items.map((item) => {
    if (!item.candidates?.length && !item.triedInfoHashes?.length) return item;
    const { candidates: _c, triedInfoHashes: _t, ...rest } = item;
    return rest;
  });
}

/** Persist downloads without candidates (retry uses in-memory / reject-exe events). */
function slimDownloadsForStore(items: DownloadItem[]): DownloadItem[] {
  return items.map((item) => {
    if (!item.candidates?.length) return item;
    const { candidates: _c, ...rest } = item;
    return rest;
  });
}

let persistDownloadsTimer: NodeJS.Timeout | null = null;
let pendingPersistItems: DownloadItem[] | null = null;

function persistDownloadsDebounced(items: DownloadItem[], force = false): void {
  pendingPersistItems = items;
  const flush = () => {
    persistDownloadsTimer = null;
    const snapshot = pendingPersistItems;
    pendingPersistItems = null;
    if (!snapshot) return;
    // Never block the IPC/progress turn with sync electron-store I/O.
    setImmediate(() => {
      try {
        saveDownloads(slimDownloadsForStore(snapshot));
      } catch (err) {
        console.error('[downloads] persist failed', err);
      }
    });
  };
  if (force) {
    if (persistDownloadsTimer) {
      clearTimeout(persistDownloadsTimer);
      persistDownloadsTimer = null;
    }
    flush();
    return;
  }
  if (!persistDownloadsTimer) {
    persistDownloadsTimer = setTimeout(flush, 15000);
  }
}

function flushDownloadsSyncOnQuit(): void {
  if (persistDownloadsTimer) {
    clearTimeout(persistDownloadsTimer);
    persistDownloadsTimer = null;
  }
  const snapshot = pendingPersistItems;
  pendingPersistItems = null;
  if (!snapshot) return;
  try {
    saveDownloads(slimDownloadsForStore(snapshot));
  } catch (err) {
    console.error('[downloads] sync quit persist failed', err);
  }
}

let lastDownloadsUiKey = '';

function pushDownloads(opts?: { persist?: 'debounce' | 'now' | 'skip' }) {
  const items = downloadEngine.list();
  const mode = opts?.persist ?? 'debounce';
  if (mode === 'now') persistDownloadsDebounced(items, true);
  else if (mode === 'debounce') persistDownloadsDebounced(items, false);
  const slim = slimDownloadsForUi(items);
  const key = slim
    .map(
      (i) =>
        `${i.id}:${i.status}:${Math.round((i.progress || 0) * 100)}:${Math.round(i.downloadSpeed || 0)}:${i.numSeeders || 0}:${i.numPeers || 0}:${i.error || ''}`
    )
    .join('|');
  if (key === lastDownloadsUiKey && mode === 'debounce') return;
  lastDownloadsUiKey = key;
  mainWindow?.webContents.send('downloads:update', slim);
  addonHost.touchDownloads();
}

function notify(message: string, kind: 'info' | 'ok' | 'warn' | 'error' = 'info') {
  mainWindow?.webContents.send('app:toast', { message, kind });
  const level = kind === 'error' ? 'error' : kind === 'warn' ? 'warn' : 'info';
  activityLog[level]('toast', message);
}

let lastLoggedVpnState: string | null = null;

function pushVpnStatus(extra?: Partial<AppSettings>): void {
  const settings = { ...getSettings(), ...(extra || {}) };
  const status: VpnStatus = vpnManager.getStatus(settings);
  mainWindow?.webContents.send('vpn:status', status);
  const stateKey = `${status.state || ''}|${status.killSwitch ? 1 : 0}|${status.bindAddress || ''}`;
  if (stateKey !== lastLoggedVpnState) {
    lastLoggedVpnState = stateKey;
    activityLog.info('vpn', `Status: ${status.state || 'unknown'}`, {
      killSwitch: !!status.killSwitch,
      bind: status.bindAddress || '',
      message: status.message || '',
    });
  }
}

function torrentVpnHold(): boolean {
  const s = getSettings();
  return !!(s.vpnEnabled && s.vpnRequireForTorrents && !vpnManager.isConnected());
}

/** Dedup key so handshake status spam does not re-apply / kick. */
let lastTorrentBindKey = '';

function applyTorrentBindFromVpn(): void {
  const bindAddress = vpnManager.getBindAddress();
  const bindIfIndex = vpnManager.getBindIfIndex();
  const vpnHold = torrentVpnHold();
  const processFolder = getSettings().processFolder || '';
  const key = `${bindAddress ?? ''}|${bindIfIndex ?? ''}|${vpnHold ? 1 : 0}|${processFolder}`;
  // Status-only updates while connecting (same bind/hold) are a no-op.
  if (key === lastTorrentBindKey) return;
  lastTorrentBindKey = key;
  downloadEngine.applySettings({
    bindAddress,
    bindIfIndex,
    vpnHold,
    processFolder,
  });
  // Mid-handshake: do not kick the torrent queue — wait until connected/disconnected.
  if (vpnManager.isConnecting()) return;
  downloadEngine.kickQueue();
}

/** When VPN is required for torrents, block starts until connected. */
function assertVpnAllowsTorrents(): void {
  const s = getSettings();
  if (!s.vpnEnabled || !s.vpnRequireForTorrents) return;
  if (!vpnManager.isConnected()) {
    throw new Error('VPN kill switch: OpenVPN is not connected. Torrents are blocked.');
  }
}

let lastVpnKillAlertAt = 0;
let vpnReconnectAttempt = false;

function alertVpnKillSwitch(detail: string): void {
  const now = Date.now();
  if (now - lastVpnKillAlertAt < 60_000) return;
  lastVpnKillAlertAt = now;
  const msg = `Nightfeed VPN kill switch: ${detail} Torrents are paused until OpenVPN is connected.`;
  notify(msg, 'error');
  void telegramBot.notifyAdminChats(getSettings(), msg).catch(() => undefined);
}

function localDayStamp(d = new Date()): string {
  const y = d.getFullYear();
  const m = String(d.getMonth() + 1).padStart(2, '0');
  const day = String(d.getDate()).padStart(2, '0');
  return `${y}-${m}-${day}`;
}

async function maybeSendDailyBriefing(): Promise<void> {
  const s = getSettings();
  if (!s.telegramEnabled || !s.telegramDailyBriefing) return;
  const hour = Math.min(23, Math.max(0, s.telegramDailyBriefingHour ?? 9));
  const now = new Date();
  if (now.getHours() < hour) return;
  const today = localDayStamp(now);
  if (getLastDailyBriefingDate() === today) return;
  const since = Date.now() - 24 * 60 * 60 * 1000;
  const items = getDownloadHistory().filter((h) => {
    const t = Date.parse(h.at);
    return Number.isFinite(t) && t >= since;
  });
  setLastDailyBriefingDate(today);
  if (!items.length) return;
  const lines = [
    `<b>Nightfeed daily briefing</b>`,
    `${items.length} download${items.length === 1 ? '' : 's'} in the last 24 hours:`,
    ...items.slice(0, 40).map((h) => `• ${escapeHtml(h.title)}`),
  ];
  if (items.length > 40) lines.push(`…and ${items.length - 40} more`);
  const photo = items.find((h) => h.posterUrl)?.posterUrl || null;
  await telegramBot.notifyAdminChats(s, lines.join('\n'), undefined, photo);
}

function startVpnFromSettings(): Promise<void> {
  const s = getSettings();
  if (!s.vpnEnabled || !s.vpnConfigPath) return Promise.resolve();
  return vpnManager
    .connect({
      configPath: s.vpnConfigPath,
      username: s.vpnUsername || '',
      password: s.vpnPassword || '',
    })
    .then(() => undefined)
    .catch(() => undefined);
}

async function autoConnectVpnOnLaunch(): Promise<void> {
  const s = getSettings();
  applyTorrentBindFromVpn();
  if (!s.vpnEnabled || !s.vpnConfigPath) return;
  notify('Connecting OpenVPN…', 'info');
  await startVpnFromSettings();
  applyTorrentBindFromVpn();
  pushVpnStatus();
  if (s.vpnRequireForTorrents) {
    setTimeout(() => {
      if (!vpnManager.isConnected() && getSettings().vpnRequireForTorrents) {
        applyTorrentBindFromVpn();
        pushVpnStatus();
        alertVpnKillSwitch('OpenVPN did not connect after startup.');
      }
    }, 60000);
  }
}

function pushUpdateStatus() {
  mainWindow?.webContents.send('update:status', { ...updateState });
}

function downloadingKeys(): Set<string> {
  return downloadEngine.getDownloadingKeys();
}

function downloadingMovieIds(): Set<number> {
  return downloadEngine.getDownloadingMovieIds();
}

function slimShowForDownload(show: Show): Show {
  return {
    tmdbId: show.tmdbId,
    name: show.name,
    libraryPath: show.libraryPath || '',
  } as Show;
}

function slimMovieForDownload(movie: Movie): Movie {
  return {
    tmdbId: movie.tmdbId,
    title: movie.title,
    libraryPath: movie.libraryPath || '',
    releaseYear: movie.releaseYear,
  } as Movie;
}

function showForDownload(show: Show, seasonNumber: number): Show {
  const roots = tvRoots();
  return {
    ...slimShowForDownload(show),
    libraryPath: showRootForSeason(show, roots, seasonNumber),
  };
}

function qualityRules(
  kind: 'episode' | 'movie',
  preferredOverride?: Resolution | null,
  show?: Show | null
): QualityRules {
  const s = getSettings();
  const preferred =
    (preferredOverride ||
      (kind === 'movie' ? s.defaultMovieResolution || s.defaultResolution : s.defaultResolution)) as Resolution;
  const minimum =
    (kind === 'episode' && show?.minimumResolution
      ? show.minimumResolution
      : kind === 'movie'
        ? s.minimumMovieResolution || s.minimumResolution
        : s.minimumResolution) || '720p';
  const tv720 = show?.minSizeMb720p != null ? show.minSizeMb720p : s.minSizeMbTv720p;
  const tv1080 = show?.minSizeMb1080p != null ? show.minSizeMb1080p : s.minSizeMbTv1080p;
  const tv2160 = show?.minSizeMb2160p != null ? show.minSizeMb2160p : s.minSizeMbTv2160p;
  return {
    preferred,
    minimum: minimum as Resolution,
    minSizeMb: {
      '720p': (kind === 'movie' ? s.minSizeMbMovie720p : tv720) || 0,
      '1080p': (kind === 'movie' ? s.minSizeMbMovie1080p : tv1080) || 0,
      '2160p': (kind === 'movie' ? s.minSizeMbMovie2160p : tv2160) || 0,
    },
    minSeeders: typeof s.minSeeders === 'number' ? s.minSeeders : 8,
  };
}

/** A torrent the user picked in Get is not rejected for being under the size floor. */
function qualityRulesForPick(rules: QualityRules, ignoreMinSize?: boolean): QualityRules {
  if (!ignoreMinSize) return rules;
  return {
    ...rules,
    minSizeMb: { '720p': 0, '1080p': 0, '2160p': 0 },
  };
}

function currentLibraryResolution(
  localPath: string | undefined,
  stored?: Resolution | null
): Resolution | null {
  if (stored) return stored;
  if (!localPath) return null;
  return detectResolution(path.basename(localPath));
}

function needsPreferredUpgrade(
  current: Resolution | null | undefined,
  preferred: Resolution
): boolean {
  if (!current) return false;
  return resolutionRank(current) < resolutionRank(preferred);
}

function movieForDownload(movie: Movie): Movie {
  const roots = movieRoots();
  return {
    ...slimMovieForDownload(movie),
    libraryPath: getMovieRoot(movie, roots[0] || '', roots),
  };
}

function tvRoots(s = getSettings()): string[] {
  return uniqueRoots(s.libraryRoots, s.libraryRoot);
}

function movieRoots(s = getSettings()): string[] {
  return uniqueRoots(s.movieLibraryRoots, s.movieLibraryRoot);
}

function withMovieLocalStatus(movie: Movie): Movie {
  const s = getSettings();
  return applyMovieLocalStatus(movie, s.movieLibraryRoot, downloadingMovieIds(), movieRoots(s));
}



function applyLoginItem(enabled: boolean) {
  try {
    app.setLoginItemSettings({ openAtLogin: !!enabled });
  } catch {
    // unsupported platforms / environments
  }
}

function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

/** Yield the main event loop so IPC / UI stay responsive during long refresh/hunt jobs. */
function yieldMain(): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, 0));
}

function episodeMetaMaps() {
  return {
    overrides: getEpisodeOverrides(),
    resolutions: getEpisodeResolutions(),
  };
}

function pad2(n: number): string {
  return String(n).padStart(2, '0');
}

/** Unset / undefined means monitored (back-compat for existing library). */
function isMonitored(item: { monitored?: boolean } | null | undefined): boolean {
  return item?.monitored !== false;
}


function shortInfoHash(hashOrMagnet?: string | null): string {
  const raw = (hashOrMagnet || '').trim();
  if (!raw) return '';
  const fromMagnet = extractInfoHash(raw);
  const h = (fromMagnet || raw).toLowerCase().replace(/[^a-f0-9]/g, '');
  return h ? h.slice(0, 8) : '';
}

function enabledTorrentSourceIds(settings: AppSettings): string[] {
  const src = { ...DEFAULT_TORRENT_SOURCES, ...(settings.torrentSources || {}) };
  return (Object.keys(src) as Array<keyof typeof src>).filter((k) => !!(src as any)[k]).map(String);
}

function sourcesInResults(results: Array<{ source?: string }> | undefined): string {
  const set = new Set<string>();
  for (const r of results || []) {
    if (r?.source) set.add(String(r.source));
  }
  return set.size ? Array.from(set).sort().join(',') : '(none)';
}

function describeTorrentChoice(
  best: {
    title?: string;
    magnet?: string;
    infoHash?: string;
    resolution?: Resolution | null;
    seeders?: number;
    source?: string;
  },
  opts: {
    preferred: Resolution;
    upgrade?: boolean;
    triedSkipped: number;
    healthyCount: number;
    mode: 'auto' | 'upgrade' | 'try-next' | 'manual';
  }
): string {
  const title = String(best.title || 'torrent').slice(0, 120);
  const hash = shortInfoHash(best.infoHash || best.magnet);
  const bits: string[] = [`"${title}"`];
  if (hash) bits.push(`hash ${hash}`);
  if (best.resolution) bits.push(String(best.resolution));
  else {
    const guessed = detectResolution(title);
    if (guessed) bits.push(guessed);
  }
  if (typeof best.seeders === 'number') bits.push(`${best.seeders} seeders`);
  if (best.source) bits.push(`via ${best.source}`);
  const why: string[] = [];
  if (opts.mode === 'try-next') why.push('next after abandon/reject');
  else if (opts.mode === 'upgrade' || opts.upgrade) why.push('upgrade hunt');
  else if (opts.mode === 'manual') why.push('manual start');
  else why.push('auto hunt');
  const res = best.resolution || detectResolution(title);
  if (res === opts.preferred) why.push(`preferred ${opts.preferred}`);
  else if (res) why.push(`${res} (preferred ${opts.preferred})`);
  else why.push(`preferred ${opts.preferred}`);
  if (typeof best.seeders === 'number') why.push(`${best.seeders} seeders`);
  if (opts.triedSkipped > 0) {
    why.push(`skipped ${opts.triedSkipped} tried hash${opts.triedSkipped === 1 ? '' : 'es'}`);
  }
  if (opts.healthyCount > 0) {
    why.push(`highest rank of ${opts.healthyCount} healthy`);
  }
  return `${bits.join(', ')} — ${why.join(', ')}`;
}

function cancelReasonFromError(error?: string | null): string {
  const e = (error || '').trim();
  if (!e) return 'rejected';
  if (/no progress for 1 hour/i.test(e)) return '1h no progress (stuck)';
  if (/below minimum|too small|resolution/i.test(e)) return `quality reject (${e})`;
  if (/\.exe|non-video|payload/i.test(e)) return `exe/payload reject (${e})`;
  return e;
}


function toCandidates(results: Array<{ magnet: string; infoHash?: string; title?: string }>): TorrentCandidate[] {
  return (results || [])
    .filter((r) => r?.magnet)
    .map((r) => ({
      magnet: r.magnet,
      infoHash: (r.infoHash || extractInfoHash(r.magnet) || '').toLowerCase() || undefined,
      title: r.title,
    }));
}

function toHealthyPreferredCandidates(
  results: Array<{
    magnet: string;
    infoHash?: string;
    title?: string;
    seeders?: number;
    resolution?: Resolution | null;
    size?: number;
  }>,
  preferred: Resolution,
  kind: 'episode' | 'movie',
  show?: Show | null,
  upgradeOnly = false
): TorrentCandidate[] {
  const rules = qualityRules(kind, preferred, show);
  const filtered = upgradeOnly
    ? filterUpgradeResults(results as any, preferred, kind, rules)
    : filterQualityResults(results as any, preferred, kind, rules);
  return toCandidates(filtered);
}

function durableTriedKey(item: {
  kind?: string;
  movieId?: number;
  showId?: number;
  seasonNumber?: number;
  episodeNumber?: number;
}): string | null {
  if (item.kind === 'movie' && item.movieId != null) return triedMovieKey(item.movieId);
  if (item.showId != null && item.seasonNumber != null && item.episodeNumber != null) {
    return triedEpisodeKey(item.showId, item.seasonNumber, item.episodeNumber);
  }
  return null;
}

/** Persist rejected/cancelled/stuck infohashes for this episode/movie. */
function rememberTriedFromItem(item: DownloadItem): string[] {
  const key = durableTriedKey(item);
  if (!key) return item.triedInfoHashes || [];
  const hashes: string[] = [];
  if (item.infoHash) hashes.push(item.infoHash);
  const fromMagnet = extractInfoHash(item.magnet || '');
  if (fromMagnet) hashes.push(fromMagnet);
  for (const h of item.triedInfoHashes || []) hashes.push(h);
  return addTriedTorrents(key, hashes);
}

/** Cancel active/queued/paused downloads for an episode (e.g. user set Ignored). Remembers tried hashes. */
function cancelActiveDownloadsForEpisode(
  showId: number,
  season: number,
  episode: number,
  reason: string
): number {
  let n = 0;
  for (const item of downloadEngine.list()) {
    if (
      item.showId === showId &&
      item.seasonNumber === season &&
      item.episodeNumber === episode &&
      (item.status === 'downloading' || item.status === 'queued' || item.status === 'paused')
    ) {
      rememberTriedFromItem(item);
      downloadEngine.cancel(item.id);
      activityLog.info('download', `Cancel: ${item.name || `${showId} S${pad2(season)}E${pad2(episode)}`}`, {
        reason,
        infoHash: shortInfoHash(item.infoHash || item.magnet) || item.infoHash || '',
      });
      n += 1;
    }
  }
  if (n) pushDownloads({ persist: 'now' });
  return n;
}

function loadTriedForEpisode(showId: number, season: number, episode: number): string[] {
  return getTriedTorrents(triedEpisodeKey(showId, season, episode));
}

function loadTriedForMovie(movieId: number): string[] {
  return getTriedTorrents(triedMovieKey(movieId));
}

function filterResultsSkippingTried<T extends { magnet?: string; infoHash?: string }>(
  results: T[],
  tried: Iterable<string>
): T[] {
  const set = new Set(Array.from(tried).map((h) => h.toLowerCase()).filter(Boolean));
  if (!set.size) return results;
  return (results || []).filter((r) => {
    const h = (r.infoHash || extractInfoHash(r.magnet || '') || '').toLowerCase();
    return !h || !set.has(h);
  });
}

function pickNextCandidate(
  candidates: TorrentCandidate[] | undefined,
  tried: Set<string>,
  currentMagnet?: string
): TorrentCandidate | null {
  for (const c of candidates || []) {
    if (!c?.magnet) continue;
    const h = (c.infoHash || extractInfoHash(c.magnet) || '').toLowerCase();
    if (h && tried.has(h)) continue;
    if (!h && currentMagnet && c.magnet === currentMagnet) continue;
    if (h) return c;
    if (c.magnet !== currentMagnet) return c;
  }
  return null;
}

async function tryNextAfterExeReject(item: DownloadItem): Promise<void> {
  const settings = getSettings();
  // User Ignored must stop try-next even if a reject raced in after the override.
  if (
    item.showId != null &&
    item.seasonNumber != null &&
    item.episodeNumber != null &&
    getEpisodeOverride(item.showId, item.seasonNumber, item.episodeNumber) === 'ignored'
  ) {
    rememberTriedFromItem(item);
    activityLog.info('download', `Skip try-next: episode ignored — ${item.name}`, {
      reason: 'ignored',
      infoHash: shortInfoHash(item.infoHash || item.magnet) || item.infoHash || '',
    });
    pushDownloads({ persist: 'now' });
    return;
  }
  // Durable + in-memory tried set so the same magnet is never re-picked.
  const durable = rememberTriedFromItem(item);
  const tried = new Set(durable.map((h) => h.toLowerCase()));
  if (item.infoHash) tried.add(item.infoHash.toLowerCase());
  const curHash = extractInfoHash(item.magnet || '');
  if (curHash) tried.add(curHash.toLowerCase());

  let candidates = item.candidates ? [...item.candidates] : [];
  let next = pickNextCandidate(candidates, tried, item.magnet);

  // Re-search and skip already-tried infohashes when no stored next candidate
  if (!next) {
    try {
      if (item.kind === 'movie' && item.movieId != null) {
        const movie = getMovies().find((m) => m.tmdbId === item.movieId);
        if (movie) {
          const preferred = (movie.preferredResolution ||
            settings.defaultMovieResolution ||
            settings.defaultResolution) as Resolution;
          const res = await searchMovieTorrents(
            settings,
            movie.title,
            movie.releaseYear,
            preferred,
            { imdbId: movie.imdbId, releaseDate: movie.releaseDate }
          );
          candidates = toHealthyPreferredCandidates(
            filterResultsSkippingTried(res.results, tried),
            preferred,
            'movie'
          );
          next = pickNextCandidate(candidates, tried, item.magnet);
        }
      } else if (item.showId != null && item.seasonNumber != null && item.episodeNumber != null) {
        const show = getShows().find((s) => s.tmdbId === item.showId);
        if (show) {
          const preferred = (show.preferredResolution || settings.defaultResolution) as Resolution;
          let airDate: string | null | undefined;
          for (const seasonObj of show.seasons || []) {
            const ep = (seasonObj.episodes || []).find(
              (e) =>
                e.seasonNumber === item.seasonNumber && e.episodeNumber === item.episodeNumber
            );
            if (ep) {
              airDate = ep.airDate;
              break;
            }
          }
          const res = await searchEpisodeTorrents(
            settings,
            show.name,
            item.seasonNumber,
            item.episodeNumber,
            preferred,
            { imdbId: show.imdbId, mazeId: show.tmdbId, airDate }
          );
          candidates = toHealthyPreferredCandidates(
            filterResultsSkippingTried(res.results, tried),
            preferred,
            'episode'
          );
          next = pickNextCandidate(candidates, tried, item.magnet);
        }
      }
    } catch {
      // search failure — fall through to "no alternative"
    }
  }

  const abandonReason = cancelReasonFromError(item.error);
  activityLog.warn('download', `Abandon: ${item.name}`, {
    reason: abandonReason,
    infoHash: shortInfoHash(item.infoHash || item.magnet) || item.infoHash || '',
    error: item.error || '',
  });
  notify(`Skipped: ${item.error || 'bad torrent'} — trying another for ${item.name}`, 'warn');

  if (!next?.magnet) {
    activityLog.warn('download', `No alternative after abandon: ${item.name}`, {
      reason: abandonReason,
      tried: tried.size,
    });
    notify(`No alternative torrents after skipping ${item.name}`, 'error');
    pushDownloads({ persist: 'now' });
    return;
  }

  const triedList = Array.from(tried);
  const preferredForNext = (
    item.kind === 'movie'
      ? (getMovies().find((m) => m.tmdbId === item.movieId)?.preferredResolution ||
          settings.defaultMovieResolution ||
          settings.defaultResolution)
      : (getShows().find((s) => s.tmdbId === item.showId)?.preferredResolution ||
          settings.defaultResolution)
  ) as Resolution;
  const nextRes = detectResolution(next.title || '');
  activityLog.info(
    'download',
    `Chose next: ${describeTorrentChoice(
      { title: next.title, magnet: next.magnet, infoHash: next.infoHash, resolution: nextRes },
      {
        preferred: preferredForNext,
        triedSkipped: triedList.length,
        healthyCount: candidates.length,
        mode: 'try-next',
      }
    )}`,
    { replacing: item.name, reason: abandonReason }
  );
  try {
    if (item.kind === 'movie' && item.movieId != null) {
      const movie = getMovies().find((m) => m.tmdbId === item.movieId);
      if (!movie) throw new Error('Movie not found');
      await downloadEngine.startMovie({
        magnet: next.magnet,
        movie: movieForDownload(movie),
        movieLibraryRoot: movieRoots(settings)[0] || settings.movieLibraryRoot,
        candidates,
        triedInfoHashes: triedList,
        quality: qualityRules(
          'movie',
          movie.preferredResolution || settings.defaultMovieResolution || settings.defaultResolution
        ),
      });
      upsertMovie(withMovieLocalStatus(movie));
      emitMoviesChanged();
    } else {
      const show = getShows().find((s) => s.tmdbId === item.showId);
      if (!show) throw new Error('Show not found');
      await downloadEngine.start({
        magnet: next.magnet,
        show: showForDownload(show, item.seasonNumber),
        libraryRoot: tvRoots(settings)[0] || settings.libraryRoot,
        seasonNumber: item.seasonNumber,
        episodeNumber: item.episodeNumber,
        episodeTitle: item.episodeTitle,
        candidates,
        triedInfoHashes: triedList,
        quality: qualityRules('episode', show.preferredResolution || settings.defaultResolution, show),
      });
      emitLibraryChanged();
    }
    pushDownloads({ persist: 'now' });
  } catch (err) {
    activityLog.error(
      'download',
      `Failed to start next torrent for ${item.name}: ${err instanceof Error ? err.message : String(err)}`
    );
    notify(
      `Failed to start next torrent: ${err instanceof Error ? err.message : String(err)}`,
      'error'
    );
  }
}

async function maybeFtpUpload(localPath: string | undefined, label: string): Promise<void> {
  const settings = getSettings();
  if (!settings.ftpEnabled || !localPath) return;
  activityLog.info('ftp', `Upload start: ${label}`);
  fileTransferInFlight += 1;
  try {
    await uploadViaPool(settings, localPath);
    activityLog.info('ftp', `Upload ok: ${label}`);
    notify(`FTP uploaded: ${label}`, 'ok');
  } catch (err) {
    // Local success stands; never undo. Never include password in message.
    activityLog.warn(
      'ftp',
      `Upload failed: ${label}: ${err instanceof Error ? err.message : String(err)}`
    );
    notify(`FTP upload failed: ${err instanceof Error ? err.message : String(err)}`, 'warn');
  } finally {
    fileTransferInFlight = Math.max(0, fileTransferInFlight - 1);
  }
}

function withLocalStatuses(show: Show): Show {
  const s = getSettings();
  return applyLocalStatuses(
    show,
    s.libraryRoot,
    downloadingKeys(),
    tvRoots(s),
    episodeMetaMaps()
  );
}

/** Upsert Kodi/Plex tvshow.nfo for a show folder when it exists. */
async function upsertShowNfo(show: Show, opts?: { log?: boolean }): Promise<string | null> {
  const s = getSettings();
  try {
    const p = await ensureTvShowNfo(show, s.libraryRoot, tvRoots(s));
    if (p && opts?.log !== false) {
      activityLog.info('library', `NFO written: tvshow.nfo (${show.name})`, { path: p });
    }
    return p;
  } catch (err) {
    if (opts?.log !== false) {
      const msg = err instanceof Error ? err.message : String(err);
      activityLog.warn('library', `NFO failed: ${show.name}`, { error: msg });
    }
    return null;
  }
}

function logNfoWritten(
  paths: string[] | undefined,
  label: string
): void {
  for (const p of paths || []) {
    if (!p) continue;
    activityLog.info('library', `NFO written: ${path.basename(p)} (${label})`, { path: p });
  }
}

let libraryChangedTimer: NodeJS.Timeout | null = null;
/** Coalesce rapid library:changed during mass import / bulk ops. */
function emitLibraryChanged(immediate = false) {
  if (immediate) {
    if (libraryChangedTimer) {
      clearTimeout(libraryChangedTimer);
      libraryChangedTimer = null;
    }
    mainWindow?.webContents.send('library:changed');
    addonHost.touchLibrary();
    return;
  }
  if (libraryChangedTimer) clearTimeout(libraryChangedTimer);
  libraryChangedTimer = setTimeout(() => {
    libraryChangedTimer = null;
    mainWindow?.webContents.send('library:changed');
    addonHost.touchLibrary();
  }, 200);
}

function emitMoviesChanged() {
  mainWindow?.webContents.send("movies:changed");
  addonHost.touchLibrary();
}

/** Grid payload: counts from stored statuses — no disk scan, no season trees over IPC. */
function toShowListItem(show: Show, downloading: Set<string>): ShowListItem {
  let missingCount = 0;
  let episodeCount = 0;
  let downloadedCount = 0;
  for (const season of show.seasons || []) {
    for (const ep of season.episodes || []) {
      episodeCount += 1;
      const key = episodeKey(show.tmdbId, ep.seasonNumber, ep.episodeNumber);
      if (downloading.has(key)) continue;
      if (ep.status === 'missing' || ep.status === 'aired') missingCount += 1;
      if (ep.status === 'downloaded') downloadedCount += 1;
    }
  }
  return {
    id: show.id,
    tmdbId: show.tmdbId,
    name: show.name,
    posterPath: show.posterPath,
    status: show.status,
    firstAirDate: show.firstAirDate,
    missingCount,
    episodeCount,
    downloadedCount,
    monitored: show.monitored,
  };
}

function listShowSummaries(): ShowListItem[] {
  const downloading = downloadingKeys();
  return getShows().map((s) => toShowListItem(s, downloading));
}

function listCalendarEpisodes(from: string, to: string): CalendarEpisode[] {
  const start = String(from || '').slice(0, 10);
  const end = String(to || '').slice(0, 10);
  if (!/^\d{4}-\d{2}-\d{2}$/.test(start) || !/^\d{4}-\d{2}-\d{2}$/.test(end)) return [];
  const downloading = downloadingKeys();
  const items: CalendarEpisode[] = [];
  for (const show of getShows()) {
    for (const season of show.seasons || []) {
      for (const ep of season.episodes || []) {
        if (!ep.airDate) continue;
        const day = ep.airDate.slice(0, 10);
        if (day < start || day > end) continue;
        const key = episodeKey(show.tmdbId, ep.seasonNumber, ep.episodeNumber);
        items.push({
          tmdbId: show.tmdbId,
          showName: show.name,
          posterPath: show.posterPath,
          seasonNumber: ep.seasonNumber,
          episodeNumber: ep.episodeNumber,
          name: ep.name,
          airDate: day,
          status: downloading.has(key) ? 'downloading' : ep.status,
        });
      }
    }
  }
  items.sort((a, b) => {
    const d = a.airDate.localeCompare(b.airDate);
    if (d) return d;
    const s = a.showName.localeCompare(b.showName);
    if (s) return s;
    if (a.seasonNumber !== b.seasonNumber) return a.seasonNumber - b.seasonNumber;
    return a.episodeNumber - b.episodeNumber;
  });
  return items;
}

async function refreshOne(show: Show): Promise<Show> {
  const settings = getSettings();
  const detailed = await fetchShowDetail(
    show.tmdbId,
    settings.libraryRoot,
    show,
    downloadingKeys(),
    tvRoots(settings),
    episodeMetaMaps()
  );
  upsertShow(detailed);
  await upsertShowNfo(detailed);
  return detailed;
}

type AutoDownloadNotify = { notifyChatId?: number; telegramRequestId?: string };

function applyHuntLogs(logs: HuntLogLine[]): void {
  for (const line of logs || []) {
    const meta = line.meta;
    if (line.level === 'warn') activityLog.warn(line.category as any, line.message, meta);
    else activityLog.info(line.category as any, line.message, meta);
  }
}

/** Episode keys with download activity (queued/downloading/paused/done) — matches hasEpisodeActivity. */
function activeEpisodeActivityKeys(): string[] {
  const keys: string[] = [];
  for (const item of downloadEngine.list()) {
    if (
      item.showId != null &&
      item.seasonNumber != null &&
      item.episodeNumber != null &&
      (item.status === 'downloading' ||
        item.status === 'queued' ||
        item.status === 'paused' ||
        item.status === 'done')
    ) {
      keys.push(`${item.showId}:${item.seasonNumber}:${item.episodeNumber}`);
    }
  }
  return keys;
}

function activeMovieActivityIds(): number[] {
  const ids: number[] = [];
  for (const item of downloadEngine.list()) {
    if (
      item.kind === 'movie' &&
      item.movieId != null &&
      (item.status === 'downloading' ||
        item.status === 'queued' ||
        item.status === 'paused' ||
        item.status === 'done')
    ) {
      ids.push(item.movieId);
    }
  }
  return ids;
}

async function applyHuntIntents(
  intents: HuntDownloadIntent[],
  notifyCtx?: AutoDownloadNotify
): Promise<number> {
  const settings = getSettings();
  const delayMs = Math.max(0, (settings.autoDownloadDelayMinutes || 0) * 60 * 1000);
  let started = 0;
  const showById = new Map(getShows().map((s) => [s.tmdbId, s]));
  const movieById = new Map(getMovies().map((m) => [m.tmdbId, m]));

  for (const intent of intents) {
    if (settings.vpnEnabled && settings.vpnRequireForTorrents && !vpnManager.isConnected()) {
      activityLog.info('hunt', 'Hunt start held: VPN required but not connected', { vpnHold: true });
      break;
    }
    try {
      if (intent.kind === 'episode') {
        const showId = intent.showId!;
        const season = intent.seasonNumber!;
        const episode = intent.episodeNumber!;
        const epLabel =
          intent.showName && season != null && episode != null
            ? `${intent.showName} S${pad2(season)}E${pad2(episode)}`
            : 'episode';
        if (downloadEngine.hasEpisodeActivity(showId, season, episode)) {
          continue;
        }
        const show = showById.get(showId);
        if (!show) {
          activityLog.warn('hunt', `Skip intent: show ${showId} no longer in library`);
          continue;
        }
        activityLog.info('download', `Download start: ${epLabel}`, {
          choice: intent.choiceDescription,
          results: intent.resultCount,
          triedSkipped: intent.triedSkipped,
        });
        await downloadEngine.start({
          magnet: intent.magnet,
          show: showForDownload(show, season),
          libraryRoot: tvRoots(settings)[0] || settings.libraryRoot,
          seasonNumber: season,
          episodeNumber: episode,
          episodeTitle: intent.episodeTitle || '',
          candidates: intent.candidates,
          triedInfoHashes: intent.triedInfoHashes,
          notifyChatId: notifyCtx?.notifyChatId,
          telegramRequestId: notifyCtx?.telegramRequestId,
          quality: intent.quality,
        });
        started += 1;
        pushDownloads({ persist: 'now' });
        notify(
          `${intent.upgrade ? 'Upgrade' : 'Auto-download'}: ${show.name} S${pad2(season)}E${pad2(episode)}`,
          'ok'
        );
      } else {
        const movieId = intent.movieId!;
        if (downloadEngine.hasMovieActivity(movieId)) continue;
        const movie = movieById.get(movieId);
        if (!movie) {
          activityLog.warn('hunt', `Skip intent: movie ${movieId} no longer in library`);
          continue;
        }
        activityLog.info('download', `Download start: ${movie.title}`, {
          choice: intent.choiceDescription,
          results: intent.resultCount,
          triedSkipped: intent.triedSkipped,
        });
        await downloadEngine.startMovie({
          magnet: intent.magnet,
          movie: movieForDownload(movie),
          movieLibraryRoot: movieRoots(settings)[0] || settings.movieLibraryRoot,
          candidates: intent.candidates,
          triedInfoHashes: intent.triedInfoHashes,
          notifyChatId: notifyCtx?.notifyChatId,
          telegramRequestId: notifyCtx?.telegramRequestId,
          quality: intent.quality,
        });
        upsertMovie(withMovieLocalStatus(movie));
        pushDownloads({ persist: 'now' });
        emitMoviesChanged();
        if (intent.upgrade) {
          notify(`Upgrade: ${movie.title}`, 'ok');
        }
        started += 1;
      }
      if (delayMs > 0) await sleep(delayMs);
      else await sleep(800);
    } catch (err) {
      activityLog.warn(
        'hunt',
        `Failed to start hunt download: ${err instanceof Error ? err.message : String(err)}`
      );
    }
    await yieldMain();
  }
  return started;
}

async function autoDownloadForShows(
  shows: Array<Show | HuntShowDto>,
  notifyCtx?: AutoDownloadNotify
): Promise<number> {
  const settings = getSettings();
  // Telegram-approved requests may force a download pass even when autoDownload is off.
  const force = !!(notifyCtx?.notifyChatId || notifyCtx?.telegramRequestId);
  if (!settings.autoDownload && !force) {
    activityLog.info('hunt', 'Auto hunt skipped: auto-download is off');
    return 0;
  }
  if (settings.vpnEnabled && settings.vpnRequireForTorrents && !vpnManager.isConnected()) {
    activityLog.info('hunt', 'Auto hunt held: VPN required but not connected', {
      vpnHold: true,
    });
    return 0;
  }
  if (autoDownloadRunning) {
    activityLog.info('hunt', 'Auto hunt skipped: already running');
    return 0;
  }
  autoDownloadRunning = true;
  let started = 0;
  try {
    emitRefreshAllProgress({ phase: 'hunt', current: 0, total: shows.length });
    const slimShows: HuntShowDto[] = shows.map((s) => {
      const maybe = s as HuntShowDto & Partial<Show>;
      if (Array.isArray(maybe.episodes) && !Array.isArray(maybe.seasons)) {
        return maybe as HuntShowDto;
      }
      return toHuntShowDto(s as Show);
    });
    let logBuf: HuntLogLine[] = [];
    let logLines = 0;
    const flushLogs = async () => {
      if (!logBuf.length) return;
      applyHuntLogs(logBuf);
      logBuf = [];
      logLines += 1;
      if (logLines % 4 === 0) await yieldMain();
    };
    const { intents, logs, usedWorker } = await huntShowsViaPool({
      shows: slimShows,
      settings,
      force,
      overrides: getEpisodeOverrides(),
      triedTorrents: getTriedTorrentsMap(),
      activeEpisodeKeys: activeEpisodeActivityKeys(),
      onProgress: (p) => {
        emitRefreshAllProgress({
          phase: 'hunt',
          current: p.current,
          total: p.total,
          label: p.label,
        });
      },
      onLog: (line) => {
        logBuf.push(line);
        if (logBuf.length >= 20) void flushLogs();
      },
    });
    await flushLogs();
    activityLog.info(
      'hunt',
      usedWorker ? 'Auto hunt plan ready (hunt-worker)' : 'Auto hunt plan ready (main-fallback)',
      { intents: intents.length }
    );
    applyHuntLogs(logs);
    started = await applyHuntIntents(intents, notifyCtx);
  } finally {
    autoDownloadRunning = false;
  }
  activityLog.info('hunt', `Auto hunt done: started ${started} download(s)`);
  if (started > 0) {
    notify(`Started ${started} auto-download${started === 1 ? '' : 's'}`, 'ok');
  }
  return started;
}

async function addMovieById(tmdbId: number): Promise<Movie> {
  const settings = getSettings();
  if (!(settings.movieLibraryRoot || '').trim()) {
    throw new Error('Set a movie library folder in Settings before adding movies');
  }
  const existing = getMovies().find((m) => m.tmdbId === tmdbId);
  const movie = await fetchMovieDetail(
    tmdbId,
    settings.movieLibraryRoot,
    existing,
    downloadingMovieIds(),
    movieRoots(settings)
  );
  upsertMovie(movie);
  emitMoviesChanged();
  return withMovieLocalStatus(movie);
}

type MovieHuntSkipCounts = {
  paused: number;
  vpn: number;
  downloading: number;
  have: number;
  status: number;
  noCandidates: number;
};

function emptyMovieHuntSkips(): MovieHuntSkipCounts {
  return { paused: 0, vpn: 0, downloading: 0, have: 0, status: 0, noCandidates: 0 };
}

function summarizeMovieHuntSkips(skips: MovieHuntSkipCounts): string {
  const parts: string[] = [];
  if (skips.have) parts.push(`${skips.have} already-have`);
  if (skips.paused) parts.push(`${skips.paused} paused`);
  if (skips.downloading) parts.push(`${skips.downloading} already downloading`);
  if (skips.status) parts.push(`${skips.status} other status`);
  if (skips.vpn) parts.push(`${skips.vpn} VPN hold`);
  if (skips.noCandidates) parts.push(`${skips.noCandidates} no candidates`);
  return parts.length ? parts.join(', ') : 'none';
}

async function autoDownloadMovie(
  movie: Movie,
  notifyCtx?: AutoDownloadNotify,
  opts?: {
    allowUpgrade?: boolean;
    /** When true, skip INFO lines for routine skips (caller summarizes). */
    quiet?: boolean;
    skips?: MovieHuntSkipCounts;
  }
): Promise<boolean> {
  const settings = getSettings();
  const quiet = false; // v2.4.0: user wants full per-item hunt spam
  const skips = opts?.skips;
  const bump = (key: keyof MovieHuntSkipCounts) => {
    if (skips) skips[key] += 1;
  };
  const force = !!(notifyCtx?.notifyChatId || notifyCtx?.telegramRequestId);
  if (!isMonitored(movie) && !force) {
    bump('paused');
    if (!quiet) activityLog.info('hunt', `Skipped movie: ${movie.title} (monitoring paused)`);
    return false;
  }
  if (settings.vpnEnabled && settings.vpnRequireForTorrents && !vpnManager.isConnected()) {
    bump('vpn');
    if (!quiet) {
      activityLog.info('hunt', `Auto movie hunt held: ${movie.title} (VPN required but not connected)`, {
        vpnHold: true,
      });
    }
    return false;
  }
  if (downloadEngine.hasMovieActivity(movie.tmdbId)) {
    bump('downloading');
    if (!quiet) activityLog.info('hunt', `Skipped movie: ${movie.title} (already downloading)`);
    return false;
  }
  const preferred = (movie.preferredResolution ||
    settings.defaultMovieResolution ||
    settings.defaultResolution) as Resolution;
  const live = withMovieLocalStatus(movie);
  const upgrade =
    !!opts?.allowUpgrade &&
    live.status === 'downloaded' &&
    needsPreferredUpgrade(
      currentLibraryResolution(live.localPath, live.downloadedResolution),
      preferred
    );
  // Missing/forced downloads always; upgrades only when allowUpgrade.
  if (live.status === 'downloaded' && !upgrade) {
    bump('have');
    if (!quiet) {
      activityLog.info('hunt', `Skipped movie: ${movie.title} (already have / no upgrade needed)`);
    }
    return false;
  }
  if (live.status !== 'missing' && live.status !== 'downloaded' && !notifyCtx) {
    bump('status');
    if (!quiet) activityLog.info('hunt', `Skipped movie: ${movie.title} (status ${live.status})`);
    return false;
  }
  const sourceIds = enabledTorrentSourceIds(settings);
  activityLog.info(
    'hunt',
    `Checking movie: ${movie.title}${movie.releaseYear ? ` (${movie.releaseYear})` : ''} (${upgrade ? 'upgrade' : 'missing'})`,
    { preferred, sources: sourceIds.join(',') || '(none)' }
  );
  const res = await searchMovieTorrents(
    settings,
    movie.title,
    movie.releaseYear,
    preferred,
    { imdbId: movie.imdbId, releaseDate: movie.releaseDate }
  );
  const rules = qualityRules('movie', preferred);
  const triedList = loadTriedForMovie(movie.tmdbId);
  const pool = filterResultsSkippingTried(res.results, triedList);
  const triedSkipped = (res.results?.length || 0) - pool.length;
  activityLog.info(
    'search',
    `Auto movie search: ${movie.title} — ${res.results?.length || 0} result(s)`,
    {
      sourcesHit: sourcesInResults(res.results),
      triedSkipped,
      error: res.error || '',
    }
  );
  const best = upgrade
    ? pickUpgradeDownload(pool, preferred, 'movie', rules)
    : pickAutoDownload(pool, preferred, 'movie', rules);
  if (!best?.magnet) {
    bump('noCandidates');
    activityLog.info(
      'hunt',
      `Skipped movie ${movie.title}: no candidates — ${summarizeAutoRejects(pool, preferred, 'movie', rules, {
        upgrade,
        triedSkipped,
      })}`
    );
    return false;
  }
  const candidates = toHealthyPreferredCandidates(pool, preferred, 'movie', null, upgrade);
  activityLog.info(
    'download',
    `Chose torrent: ${describeTorrentChoice(best, {
      preferred,
      upgrade,
      triedSkipped,
      healthyCount: candidates.length,
      mode: upgrade ? 'upgrade' : 'auto',
    })}`,
    { movie: movie.title }
  );
  await downloadEngine.startMovie({
    magnet: best.magnet,
    movie: movieForDownload(movie),
    movieLibraryRoot: movieRoots(settings)[0] || settings.movieLibraryRoot,
    candidates,
    triedInfoHashes: triedList,
    notifyChatId: notifyCtx?.notifyChatId,
    telegramRequestId: notifyCtx?.telegramRequestId,
    quality: rules,
  });
  upsertMovie(withMovieLocalStatus(movie));
  pushDownloads({ persist: 'now' });
  emitMoviesChanged();
  if (upgrade) {
    notify(`Upgrade: ${movie.title}`, 'ok');
  }
  return true;
}

function emitRefreshAllProgress(payload: {
  phase: 'refresh' | 'hunt' | 'movies' | 'done';
  current: number;
  total: number;
  label?: string;
}) {
  mainWindow?.webContents.send('library:refreshAllProgress', payload);
}

async function autoUpgradeMovies(): Promise<number> {
  const settings = getSettings();
  if (!settings.autoDownload) return 0;
  if (settings.vpnEnabled && settings.vpnRequireForTorrents && !vpnManager.isConnected()) {
    activityLog.info('hunt', 'Movie upgrade hunt held: VPN required but not connected', {
      vpnHold: true,
    });
    return 0;
  }
  const movies = getMovies().map((m) => withMovieLocalStatus(m));
  emitRefreshAllProgress({ phase: 'movies', current: 0, total: movies.length });
  const { intents, logs, usedWorker } = await huntMoviesViaPool({
    movies,
    settings,
    allowUpgrade: true,
    triedTorrents: getTriedTorrentsMap(),
    activeMovieIds: activeMovieActivityIds(),
    onProgress: (p) => {
      emitRefreshAllProgress({
        phase: 'movies',
        current: p.current,
        total: p.total,
        label: p.label,
      });
    },
    onLog: (line) => applyHuntLogs([line]),
  });
  activityLog.info(
    'hunt',
    usedWorker
      ? 'Movie upgrade plan ready (hunt-worker)'
      : 'Movie upgrade plan ready (main-fallback)',
    { intents: intents.length }
  );
  applyHuntLogs(logs);
  const started = await applyHuntIntents(intents);
  activityLog.info('hunt', `Movie upgrade hunt done: started ${started}`);
  return started;
}

async function runRefreshAllShows(): Promise<Show[]> {
  const t0 = Date.now();
  const settings = getSettings();
  const shows = getShows();
  activityLog.info('library', `Refresh all start: ${shows.length} show(s)`);
  emitRefreshAllProgress({ phase: 'refresh', current: 0, total: shows.length });

  const huntDtos: ReturnType<typeof toHuntShowDto>[] = [];
  let upserted = 0;
  let nfoUpserted = 0;
  let lastEmitAt = 0;
  const EMIT_MS = 500;
  const PERSIST_EVERY = 5;

  beginBulkShowWrite();

  const handleBatch = async (batch: Show[]) => {
    for (const show of batch) {
      upsertShowBulk(show);
      huntDtos.push(toHuntShowDto(show));
      upserted += 1;
      const nfoPath = await upsertShowNfo(show, { log: false });
      if (nfoPath) nfoUpserted += 1;
      if (upserted % PERSIST_EVERY === 0) {
        persistBulkShowWrite();
        await yieldMain();
      }
    }
    const now = Date.now();
    if (now - lastEmitAt >= EMIT_MS) {
      lastEmitAt = now;
      emitLibraryChanged();
      await yieldMain();
    }
  };

  let failed = 0;
  let usedWorker = false;
  try {
    const res = await refreshAllViaPool({
      shows,
      libraryRoot: settings.libraryRoot,
      extraRoots: tvRoots(settings),
      downloadingKeys: Array.from(downloadingKeys()),
      overrides: getEpisodeOverrides(),
      resolutions: getEpisodeResolutions(),
      onProgress: (p) => {
        emitRefreshAllProgress({
          phase: 'refresh',
          current: p.current,
          total: p.total,
          label: p.label,
        });
      },
      onWarn: (message) => activityLog.warn('library', message),
      onShows: handleBatch,
    });
    failed = res.failed;
    usedWorker = res.usedWorker;
  } finally {
    flushBulkShowWrite();
  }
  emitLibraryChanged(true);
  await yieldMain();

  emitRefreshAllProgress({ phase: 'hunt', current: 0, total: huntDtos.length });
  const huntStarted = await autoDownloadForShows(huntDtos);
  const movieStarted = await autoUpgradeMovies();
  const ms = Date.now() - t0;
  const sec = (ms / 1000).toFixed(1);
  activityLog.info(
    'library',
    `Refresh all finished (${upserted} show(s), ${failed} failed) in ${sec}s — hunt started ${huntStarted}, movie upgrades ${movieStarted}, tvshow.nfo ${nfoUpserted}`,
    { worker: usedWorker ? 'library-worker' : 'main-fallback' }
  );
  emitRefreshAllProgress({
    phase: 'done',
    current: upserted,
    total: upserted,
  });
  mainWindow?.webContents.send('library:refreshAllDone', {
    ok: true,
    showCount: upserted,
    failed,
    huntStarted,
    movieStarted,
    durationMs: ms,
    usedWorker,
  });
  return getShows();
}

async function refreshAllShows(): Promise<Show[]> {
  if (refreshAllInFlight) return refreshAllInFlight;
  refreshAllInFlight = runRefreshAllShows().finally(() => {
    refreshAllInFlight = null;
  });
  return refreshAllInFlight;
}

function newTelegramRequestId(): string {
  return `r${Date.now().toString(36)}${Math.random().toString(36).slice(2, 6)}`;
}

function formatRequestLine(r: TelegramRequest): string {
  const type = r.mediaType === 'movie' ? 'Movie' : 'TV';
  const year = r.year ? ` (${r.year})` : '';
  return `[${r.id}] ${type}: ${r.title}${year} — ${r.status}`;
}

function emitRequestsChanged() {
  mainWindow?.webContents.send('requests:changed');
}

/** Resolve poster for a request from library or TVMaze/IMDb; persist if found. */
async function resolveRequestPoster(req: TelegramRequest): Promise<string | null> {
  if ((req.posterUrl || '').trim()) return req.posterUrl || null;
  if (req.mediaType === 'music') return null;
  try {
    if (req.mediaType === 'show') {
      const inLib = getShows().find((s) => s.tmdbId === req.mediaId);
      if (inLib?.posterPath) return inLib.posterPath;
      const res = await fetch(`https://api.tvmaze.com/shows/${req.mediaId}`, {
        headers: { Accept: 'application/json' },
      });
      if (!res.ok) return null;
      const detail = (await res.json()) as {
        image?: { medium?: string | null; original?: string | null } | null;
      };
      return detail.image?.medium || detail.image?.original || null;
    }
    const inLib = getMovies().find((m) => m.tmdbId === req.mediaId);
    if (inLib?.posterPath) return inLib.posterPath;
    const settings = getSettings();
    const detail = await fetchMovieDetail(
      req.mediaId,
      settings.movieLibraryRoot || '',
      null,
      new Set(),
      movieRoots(settings)
    );
    return detail.posterPath || null;
  } catch {
    return null;
  }
}

async function enrichTelegramRequests(requests: TelegramRequest[]): Promise<TelegramRequest[]> {
  const out: TelegramRequest[] = [];
  let changed = false;
  for (const req of requests) {
    if ((req.posterUrl || '').trim()) {
      out.push(req);
      continue;
    }
    const posterUrl = await resolveRequestPoster(req);
    if (posterUrl) {
      const updated = { ...req, posterUrl };
      upsertTelegramRequest(updated);
      out.push(updated);
      changed = true;
    } else {
      out.push(req);
    }
  }
  if (changed) emitRequestsChanged();
  return out;
}

function pickLanIpv4(): string | null {
  try {
    const nets = os.networkInterfaces();
    for (const entries of Object.values(nets)) {
      for (const e of entries || []) {
        if (e && !e.internal && (e.family === 'IPv4' || (e.family as unknown) === 4)) return e.address;
      }
    }
  } catch {
    // ignore
  }
  return null;
}

function ensureMcpSecret(settings: AppSettings): AppSettings {
  if (!settings.mcpEnabled) return settings;
  if ((settings.mcpToken || '').trim().length >= 16) return settings;
  return setSettings({ mcpToken: randomBytes(24).toString('hex') });
}

function ensureWebPortalSecrets(settings: AppSettings): AppSettings {
  let next = settings;
  if (!(next.webPortalSessionSecret || '').trim()) {
    next = setSettings({ webPortalSessionSecret: randomBytes(24).toString('hex') });
  }
  return next;
}

function applySettingsSideEffects(next: AppSettings): void {
  scheduleRefresh();
  applyLoginItem(!!next.launchOnStartup);
  const crashTask = applyCrashRestartTask(!!next.restartOnCrash);
  if (next.restartOnCrash && !crashTask.ok) {
    notify(`Could not register crash-restart task: ${crashTask.message}`, 'warn');
  }
  telegramBot.sync(next);
  const portalSettings = ensureWebPortalSecrets(next);
  webPortal.sync(portalSettings);
  activityLog.info('portal', 'Web portal settings applied', {
    enabled: !!portalSettings.webPortalEnabled,
  });
  liveTv.sync(next);
  const mcpSettings = ensureMcpSecret(next);
  nightfeedMcp.sync(mcpSettings);
  downloadEngine.applySettings({
    maxConnections: next.maxConnections,
    maxDownloadSpeedKBps: next.maxDownloadSpeedKBps,
    maxUploadSpeedKBps: next.maxUploadSpeedKBps,
    bindAddress: vpnManager.getBindAddress(),
    bindIfIndex: vpnManager.getBindIfIndex(),
    vpnHold: !!(next.vpnEnabled && next.vpnRequireForTorrents && !vpnManager.isConnected()),
    processFolder: next.processFolder || '',
  });
  configureUpdaterFeed();
  if (!next.vpnEnabled) {
    void vpnManager.disconnect();
  }
  pushVpnStatus(next);
}

/** Why a memory soft reboot must wait, or null when the app is idle. */
function memoryRestartBusy(): string | null {
  if (refreshAllInFlight) return 'library refresh';
  if (autoDownloadRunning) return 'torrent hunt';
  if (libraryScanInFlight > 0) return 'folder scan';
  if (fileTransferInFlight > 0) return 'file transfer';
  if (downloadEngine.list().some((item) => item.status === 'downloading' || item.status === 'queued')) {
    return 'downloads';
  }
  if (liveTv.isInUse()) return 'Live TV';
  if (vpnManager.isConnecting()) return 'VPN connecting';
  if (updateState.downloaded) return 'an update is ready to install';
  if (updateState.progress != null) return 'update download';
  if (updateState.checking) return 'update check';
  return null;
}

function scheduleRefresh() {
  if (refreshTimer) clearInterval(refreshTimer);
  const minutes = getSettings().refreshIntervalMinutes;
  if (!minutes || minutes <= 0) {
    activityLog.info('library', 'Scheduled refresh disabled');
    return;
  }
  activityLog.info('library', `Scheduled refresh every ${minutes} min`);
  refreshTimer = setInterval(() => {
    void refreshAllShows().catch(() => undefined);
  }, minutes * 60 * 1000);
}

function formatSpeed(bps: number): string {
  if (!bps || bps < 1024) return `${Math.round(bps || 0)} B/s`;
  if (bps < 1024 * 1024) return `${(bps / 1024).toFixed(1)} KB/s`;
  return `${(bps / (1024 * 1024)).toFixed(1)} MB/s`;
}



/** Resume incomplete torrents persisted from the previous session / after an update. */
async function restorePersistedDownloads(): Promise<void> {
  const pending = (getDownloads() || []).filter(
    (d) =>
      d?.magnet &&
      d.savePath &&
      (d.status === 'downloading' || d.status === 'queued' || d.status === 'paused')
  );
  if (!pending.length) {
    activityLog.info('download', 'Restore: no persisted downloads');
    return;
  }
  activityLog.info('download', `Restore: ${pending.length} persisted download(s)`);
  const settings = getSettings();
  let restored = 0;
  for (const item of pending) {
    try {
      if (item.kind === 'movie' && item.movieId != null) {
        const movie = getMovies().find((m) => m.tmdbId === item.movieId);
        if (!movie) continue;
        const triedMovie = Array.from(
          new Set([...(item.triedInfoHashes || []), ...loadTriedForMovie(item.movieId!)])
        );
        await downloadEngine.restore(item, {
          magnet: item.magnet,
          movie: movieForDownload(movie),
          movieLibraryRoot: movieRoots(settings)[0] || settings.movieLibraryRoot,
          candidates: item.candidates,
          triedInfoHashes: triedMovie,
          notifyChatId: item.notifyChatId,
          telegramRequestId: item.telegramRequestId,
          quality: qualityRules('movie', movie.preferredResolution),
        });
        restored += 1;
      } else if (item.showId != null && item.seasonNumber != null && item.episodeNumber != null) {
        const show = getShows().find((s) => s.tmdbId === item.showId);
        if (!show) continue;
        const triedEp = Array.from(
          new Set([
            ...(item.triedInfoHashes || []),
            ...loadTriedForEpisode(item.showId, item.seasonNumber, item.episodeNumber),
          ])
        );
        await downloadEngine.restore(item, {
          magnet: item.magnet,
          show: showForDownload(show, item.seasonNumber),
          libraryRoot: tvRoots(settings)[0] || settings.libraryRoot,
          seasonNumber: item.seasonNumber,
          episodeNumber: item.episodeNumber,
          episodeTitle: item.episodeTitle || '',
          candidates: item.candidates,
          triedInfoHashes: triedEp,
          notifyChatId: item.notifyChatId,
          telegramRequestId: item.telegramRequestId,
          quality: qualityRules('episode', show.preferredResolution, show),
        });
        restored += 1;
      }
    } catch (err) {
      console.error('[downloads] restore failed', item.id, err);
    }
  }
  if (restored) {
    pushDownloads({ persist: 'now' });
    notify(`Resumed ${restored} download${restored === 1 ? '' : 's'} from last session`, 'info');
  }
  activityLog.info('download', `Restore done: ${restored} resumed`);
}

async function importShowFromScan(mazeId: number, folderPath: string): Promise<Show> {
  const settings = getSettings();
  const existing = getShows().find((s) => s.tmdbId === mazeId);
  if (existing) {
    // Ensure libraryPath points at scanned folder if missing
    if (folderPath && !(existing.libraryPath || '').trim()) {
      const updated = { ...existing, libraryPath: folderPath };
      upsertShow(updated);
      const refreshed = await refreshOne(updated);
      return refreshed;
    }
    await upsertShowNfo(existing, { log: false });
    return withLocalStatuses(existing);
  }
  const shell = {
    id: mazeId,
    tmdbId: mazeId,
    name: '',
    overview: '',
    posterPath: null,
    backdropPath: null,
    firstAirDate: null,
    status: '',
    libraryPath: folderPath,
    seasons: [],
    addedAt: new Date().toISOString(),
  } as Show;
  let show = await fetchShowDetail(
    mazeId,
    settings.libraryRoot,
    shell,
    downloadingKeys(),
    tvRoots(settings),
    episodeMetaMaps()
  );
  show = { ...show, libraryPath: folderPath || show.libraryPath };
  show = withLocalStatuses(show);
  upsertShow(show);
  await upsertShowNfo(show);
  return show;
}

async function importMovieFromScan(movieId: number, folderPath: string): Promise<Movie> {
  const settings = getSettings();
  const roots = movieRoots(settings);
  const trimmedPath = (folderPath || '').trim();
  let isLooseFile = false;
  if (trimmedPath) {
    try {
      isLooseFile = fs.statSync(trimmedPath).isFile();
    } catch {
      isLooseFile = false;
    }
  }
  const existing = getMovies().find((m) => m.tmdbId === movieId);
  if (existing) {
    const needsPath =
      trimmedPath &&
      (isLooseFile ? !(existing.localPath || '').trim() : !(existing.libraryPath || '').trim());
    if (needsPath) {
      const patched: Movie = isLooseFile
        ? { ...existing, localPath: trimmedPath }
        : { ...existing, libraryPath: trimmedPath };
      const updated = applyMovieLocalStatus(
        patched,
        settings.movieLibraryRoot,
        downloadingMovieIds(),
        roots
      );
      upsertMovie(updated);
      emitMoviesChanged();
      return withMovieLocalStatus(updated);
    }
    return withMovieLocalStatus(existing);
  }
  const shell = {
    id: movieId,
    tmdbId: movieId,
    title: '',
    overview: '',
    posterPath: null,
    backdropPath: null,
    releaseDate: null,
    releaseYear: null,
    runtime: null,
    status: 'missing' as const,
    libraryPath: isLooseFile ? undefined : trimmedPath || undefined,
    localPath: isLooseFile ? trimmedPath : undefined,
    addedAt: new Date().toISOString(),
  } as Movie;
  let movie = await fetchMovieDetail(
    movieId,
    settings.movieLibraryRoot,
    shell,
    downloadingMovieIds(),
    roots
  );
  movie = isLooseFile
    ? { ...movie, localPath: trimmedPath || movie.localPath }
    : { ...movie, libraryPath: trimmedPath || movie.libraryPath };
  movie = applyMovieLocalStatus(movie, settings.movieLibraryRoot, downloadingMovieIds(), roots);
  upsertMovie(movie);
  emitMoviesChanged();
  return withMovieLocalStatus(movie);
}

async function runFolderScanImport(items: FolderScanImportItem[]): Promise<FolderScanImportResult> {
  const result: FolderScanImportResult = {
    added: 0,
    skipped: 0,
    failed: 0,
    errors: [],
    addedTitles: [],
  };
  const selected = (items || []).filter((i) => i.selected && i.matchId);
  const total = selected.length;
  const settings = getSettings();

  const showItems = selected.filter((i) => i.kind === 'show');
  const movieItems = selected.filter((i) => i.kind === 'movie');

  // TV: fetch metadata + disk index on the library worker (batch).
  const toFetch = showItems.filter((i) => !getShows().some((s) => s.tmdbId === i.matchId));
  result.skipped += showItems.length - toFetch.length;
  if (toFetch.length) {
    const { shows, failed, errors, usedWorker } = await fetchShowsViaPool({
      items: toFetch.map((i) => ({ mazeId: i.matchId, folderPath: i.folderPath })),
      libraryRoot: settings.libraryRoot,
      extraRoots: tvRoots(settings),
      downloadingKeys: Array.from(downloadingKeys()),
      overrides: getEpisodeOverrides(),
      resolutions: getEpisodeResolutions(),
      onProgress: (p) => {
        mainWindow?.webContents.send('library:scanProgress', {
          current: p.current,
          total: p.total || toFetch.length,
          phase: 'importing',
          label: p.label || '',
        });
      },
    });
    activityLog.info(
      'library',
      `Folder scan TV fetch: ${shows.length} ok, ${failed} failed`,
      { worker: usedWorker ? 'library-worker' : 'main-fallback' }
    );
    for (const err of errors) result.errors.push(err);
    result.failed += failed;
    for (let show of shows) {
      upsertShow(show);
      const ignoreEntries = ignoreAiredEpisodes(show);
      if (Object.keys(ignoreEntries).length) {
        setEpisodeOverridesBulk(ignoreEntries);
        show = withLocalStatuses(show);
        upsertShow(show);
      }
      result.added += 1;
      result.addedTitles.push(show.name);
    }
  }

  for (let i = 0; i < movieItems.length; i++) {
    const item = movieItems[i];
    mainWindow?.webContents.send('library:scanProgress', {
      current: toFetch.length + i + 1,
      total,
      phase: 'importing',
      label: `Movie #${item.matchId}`,
    });
    try {
      const before = getMovies().some((m) => m.tmdbId === item.matchId);
      if (before) {
        result.skipped += 1;
        continue;
      }
      const movie = await importMovieFromScan(item.matchId, item.folderPath);
      result.added += 1;
      result.addedTitles.push(movie.title);
    } catch (e) {
      result.failed += 1;
      result.errors.push(
        `movie ${item.matchId}: ${e instanceof Error ? e.message : String(e)}`
      );
    }
    await yieldMain();
  }

  mainWindow?.webContents.send('library:scanProgress', {
    current: total,
    total,
    phase: 'done',
    label: 'Import finished',
  });
  emitLibraryChanged(true);
  if (result.added || result.failed) {
    emitMoviesChanged();
  }
  return result;
}

async function addShowWithPolicy(mazeId: number, policy: AddShowPolicy = 'manual'): Promise<Show> {
  const settings = getSettings();
  const existing = getShows().find((s) => s.tmdbId === mazeId);
  let show = await fetchShowDetail(
    mazeId,
    settings.libraryRoot,
    existing,
    downloadingKeys(),
    tvRoots(settings),
    episodeMetaMaps()
  );
  upsertShow(show);
  await upsertShowNfo(show, { log: false });

  if (policy === 'future') {
    const entries = ignoreAiredEpisodes(show);
    if (Object.keys(entries).length) {
      setEpisodeOverridesBulk(entries);
      show = withLocalStatuses(show);
      upsertShow(show);
    }
  }

  if (policy === 'all') {
    // Past aired stay missing/wanted — queue auto-download for this show
    void autoDownloadForShows([show]);
  }

  emitLibraryChanged();
  return withLocalStatuses(show);
}


const UPDATE_FEED = {
  provider: 'github' as const,
  owner: 'remie1529',
  repo: 'Nightfeed',
};

/** Configure electron-updater for public remie1529/Nightfeed Releases (no token). */
function configureUpdaterFeed(): 'stable' | 'beta' {
  try {
    delete process.env.GH_TOKEN;
  } catch {
    // ignore
  }
  const channel: 'stable' | 'beta' = getSettings().updateChannel === 'beta' ? 'beta' : 'stable';
  autoUpdater.allowPrerelease = channel === 'beta';
  autoUpdater.channel = channel === 'beta' ? 'beta' : 'latest';
  autoUpdater.setFeedURL({
    ...UPDATE_FEED,
    channel: channel === 'beta' ? 'beta' : 'latest',
  });
  autoUpdater.requestHeaders = undefined as any;
  updateState.channel = channel;
  return channel;
}

const TRANSIENT_UPDATE_NET_RE =
  /ERR_NETWORK_CHANGED|ERR_INTERNET_DISCONNECTED|ERR_CONNECTION_RESET|ERR_CONNECTION_CLOSED|ERR_CONNECTION_ABORTED|ERR_CONNECTION_TIMED_OUT|ERR_TIMED_OUT|ERR_NAME_NOT_RESOLVED|ECONNRESET|ETIMEDOUT|ENOTFOUND|EAI_AGAIN/i;

let updateCheckInFlight: Promise<UpdateStatus> | null = null;
let updateDownloadInFlight: Promise<UpdateStatus> | null = null;
let suppressCheckTransientError = false;
let suppressDownloadTransientError = false;
let isQuitting = false;

function isTransientUpdateNetworkError(err: unknown): boolean {
  const msg = err instanceof Error ? err.message : String(err);
  return TRANSIENT_UPDATE_NET_RE.test(msg);
}

function formatUpdateError(err: unknown): string {
  const msg = err instanceof Error ? err.message : String(err);
  if (/\b401\b|Unauthorized/i.test(msg)) {
    return 'Update check returned 401. Releases are public — try again later or check GitHub status.';
  }
  if (/ERR_NETWORK_CHANGED/i.test(msg)) {
    return 'Network changed during update check — try again in a moment.';
  }
  if (/ERR_INTERNET_DISCONNECTED|ENOTFOUND|ERR_NAME_NOT_RESOLVED|EAI_AGAIN/i.test(msg)) {
    return 'Could not reach GitHub — check your internet connection and try again.';
  }
  if (/ERR_TIMED_OUT|ERR_CONNECTION_TIMED_OUT|ETIMEDOUT/i.test(msg)) {
    return 'Update check timed out — try again in a moment.';
  }
  return msg;
}

function setupAutoUpdater() {
  autoUpdater.autoDownload = false;
  autoUpdater.autoInstallOnAppQuit = true;
  autoUpdater.allowDowngrade = false;
  // Prefer full installer download; differential .blockmap can hang on some feeds.
  (autoUpdater as any).disableDifferentialDownload = true;
  autoUpdater.logger = {
    info: (m: unknown) => console.log('[updater]', m),
    warn: (m: unknown) => console.warn('[updater]', m),
    error: (m: unknown) => console.error('[updater]', m),
    debug: (m: unknown) => console.log('[updater]', m),
  } as any;

  autoUpdater.on('checking-for-update', () => {
    updateState.checking = true;
    updateState.error = null;
    updateState.message = 'Checking for updates…';
    activityLog.info('updater', 'Checking for updates');
    pushUpdateStatus();
  });

  autoUpdater.on('update-available', (info) => {
    updateState.checking = false;
    updateState.available = true;
    updateState.downloaded = false;
    updateState.progress = 0;
    updateState.version = info.version || null;
    updateState.message = `Update ${info.version} available — downloading…`;
    activityLog.info('updater', `Update available: v${info.version}`);
    pushUpdateStatus();
    notify(`Update ${info.version} found — downloading installer…`, 'info');
    void downloadAppUpdate();
  });

  autoUpdater.on('update-not-available', (info) => {
    const channel = getSettings().updateChannel === 'beta' ? 'beta' : 'stable';
    const ver = info.version || app.getVersion();
    updateState.checking = false;
    updateState.available = false;
    updateState.progress = null;
    updateState.version = ver;
    updateState.channel = channel;
    updateState.message =
      channel === 'beta' && !/-beta/i.test(ver)
        ? `Up to date (v${ver}) — Beta channel enabled; Rust beta will appear once published`
        : `Up to date (v${ver})`;
    activityLog.info('updater', `Up to date (v${ver}, channel=${channel})`);
    pushUpdateStatus();
  });

  autoUpdater.on('download-progress', (prog) => {
    const pct = Math.max(0, Math.min(100, Math.round(prog.percent || 0)));
    updateState.available = true;
    updateState.progress = pct;
    updateState.message = `Downloading update ${updateState.version || ''}… ${pct}%`;
    pushUpdateStatus();
  });

  autoUpdater.on('error', (err) => {
    if ((suppressCheckTransientError || suppressDownloadTransientError) && isTransientUpdateNetworkError(err)) {
      activityLog.info('updater', `Transient network error during update: ${err instanceof Error ? err.message : String(err)}`);
      return;
    }
    updateState.checking = false;
    updateState.progress = null;
    updateState.error = formatUpdateError(err);
    updateState.message = updateState.error;
    activityLog.error('updater', `Update error: ${updateState.error}`);
    pushUpdateStatus();
  });

  autoUpdater.on('update-downloaded', (info) => {
    updateState.checking = false;
    updateState.available = true;
    updateState.downloaded = true;
    updateState.progress = 100;
    updateState.version = info.version || updateState.version;
    updateState.error = null;
    updateState.message = `Update ${updateState.version} ready — restart to install`;
    activityLog.info('updater', `Update downloaded: v${updateState.version}`);
    pushUpdateStatus();
    notify(`Update ${updateState.version} ready — restart to install`, 'ok');
  });
}

async function downloadAppUpdate(): Promise<UpdateStatus> {
  if (updateState.downloaded) return { ...updateState };
  if (updateDownloadInFlight) return updateDownloadInFlight;
  const run = (async (): Promise<UpdateStatus> => {
    const retryDelays = [4000, 8000];
    configureUpdaterFeed();
    updateState.available = true;
    updateState.error = null;
    updateState.progress = updateState.progress ?? 0;
    updateState.message = `Downloading update ${updateState.version || ''}…`;
    pushUpdateStatus();
    try {
      for (let attempt = 0; attempt <= retryDelays.length; attempt++) {
        suppressDownloadTransientError = attempt < retryDelays.length;
        try {
          if (attempt > 0) configureUpdaterFeed();
          await autoUpdater.downloadUpdate();
          break;
        } catch (e) {
          if (isTransientUpdateNetworkError(e) && attempt < retryDelays.length && !isQuitting) {
            await new Promise((r) => setTimeout(r, retryDelays[attempt]));
            continue;
          }
          updateState.error = formatUpdateError(e);
          updateState.message = updateState.error;
          updateState.progress = null;
          pushUpdateStatus();
          break;
        }
      }
    } finally {
      suppressDownloadTransientError = false;
      updateDownloadInFlight = null;
    }
    return { ...updateState };
  })();
  updateDownloadInFlight = run;
  return run;
}

async function checkForUpdates(manual: boolean): Promise<UpdateStatus> {
  if (!app.isPackaged) {
    updateState.checking = false;
    updateState.message = 'Updates only apply to packaged builds';
    updateState.error = null;
    if (manual) pushUpdateStatus();
    return { ...updateState };
  }
  if (!manual && updateState.downloaded) {
    return { ...updateState };
  }
  if (updateCheckInFlight) {
    return updateCheckInFlight;
  }
  const run = (async (): Promise<UpdateStatus> => {
    const retryDelays = manual ? [2000, 4000] : [4000, 8000, 15000];
    const prevMessage = updateState.error ? null : updateState.message;
    try {
      configureUpdaterFeed();
      updateState.checking = true;
      updateState.error = null;
      pushUpdateStatus();
      for (let attempt = 0; attempt <= retryDelays.length; attempt++) {
        suppressCheckTransientError = !manual || attempt < retryDelays.length;
        try {
          if (attempt > 0) configureUpdaterFeed();
          await autoUpdater.checkForUpdates();
          break;
        } catch (e) {
          if (isTransientUpdateNetworkError(e)) {
            if (attempt < retryDelays.length && !isQuitting) {
              await new Promise((r) => setTimeout(r, retryDelays[attempt]));
              continue;
            }
            if (!manual) {
              updateState.checking = false;
              updateState.error = null;
              updateState.message = prevMessage;
              activityLog.info('updater', 'Deferred background update check after transient network change');
              pushUpdateStatus();
              break;
            }
          }
          updateState.checking = false;
          updateState.error = formatUpdateError(e);
          updateState.message = updateState.error;
          pushUpdateStatus();
          break;
        }
      }
    } finally {
      suppressCheckTransientError = false;
      updateCheckInFlight = null;
    }
    return { ...updateState };
  })();
  updateCheckInFlight = run;
  return run;
}

function wireTelegram() {
  telegramBot.setSettingsGetter(() => getSettings());
  telegramBot.setAddonCommandHandler((cmd, args, meta) => addonHost.handleTelegramCommand(cmd, args, meta));
  telegramBot.setHandlers({
    async help(chatId, _args, reply) {
      await reply(
        chatId,
        [
          'Nightfeed bot (admin)',
          '/status — library + downloads + VPN',
          '/shows — tracked shows',
          '/movies — tracked movies',
          '/missing — missing/aired episodes',
          '/check — refresh metadata (+ auto-download)',
          '/downloads — download progress',
          '/pause — pause all downloads',
          '/resume — resume queued downloads',
          '/vpn — OpenVPN status',
          '/search <query> — search TV + movies (with posters)',
          '/add <show> — add a TV show',
          '/add-movie <title> — add a movie',
          '/request-show <name> — submit a TV request',
          '/request-movie <name> — submit a movie request',
          '/approve <id>  /deny <id>  /requests',
          '/help — this list',
          ...addonHost.listTelegramCommands('admin').map((cmd) =>
            `/${cmd.command}${cmd.description ? ` — ${cmd.description}` : ''}`
          ),
        ].join('\n')
      );
    },
    async helpRequests(chatId, _args, reply) {
      await reply(
        chatId,
        [
          'Nightfeed bot (requests)',
          '/request-show <name> — request a TV show',
          '/request-movie <name> — request a movie',
          '/status — your recent requests',
          '/help — this list',
          ...addonHost.listTelegramCommands('requests').map((cmd) =>
            `/${cmd.command}${cmd.description ? ` — ${cmd.description}` : ''}`
          ),
        ].join('\n')
      );
    },
    async status(chatId, _args, reply) {
      const shows = getShows();
      const settings = getSettings();
      const dl = downloadEngine.list();
      const active = dl.filter((d) =>
        d.status === 'downloading' || d.status === 'queued' || d.status === 'paused'
      );
      let missing = 0;
      for (const s of shows) {
        for (const season of s.seasons || []) {
          for (const ep of season.episodes || []) {
            if (ep.status === 'missing' || ep.status === 'aired') missing += 1;
          }
        }
      }
      const pending = getTelegramRequests().filter((r) => r.status === 'pending').length;
      const vpn = vpnManager.getStatus(settings);
      await reply(
        chatId,
        [
          `Shows: ${shows.length}`,
          `Movies: ${getMovies().length}`,
          `Missing/aired episodes: ${missing}`,
          `Active downloads: ${active.length}`,
          `Pending requests: ${pending}`,
          `Auto-download: ${settings.autoDownload ? 'on' : 'off'}`,
          `VPN: ${vpn.state}${vpn.killSwitch ? ' · kill switch ON' : ''}`,
          `Refresh every: ${settings.refreshIntervalMinutes} min`,
          `TV library: ${settings.libraryRoot || '(not set)'}`,
          `Movie library: ${settings.movieLibraryRoot || '(not set)'}`,
        ].join('\n')
      );
    },
    async shows(chatId, _args, reply) {
      const shows = getShows();
      if (!shows.length) {
        await reply(chatId, 'No tracked shows.');
        return;
      }
      const lines = shows.map((s, i) => `${i + 1}. ${s.name} (${s.status || '—'})`);
      await reply(chatId, lines.join('\n'));
    },
    async movies(chatId, _args, reply) {
      const movies = getMovies();
      if (!movies.length) {
        await reply(chatId, 'No tracked movies.');
        return;
      }
      const lines = movies.slice(0, 40).map((m, i) => {
        const year = m.releaseYear ? ` (${m.releaseYear})` : '';
        return `${i + 1}. ${m.title}${year} — ${m.status}`;
      });
      if (movies.length > 40) lines.push(`…and ${movies.length - 40} more`);
      await reply(chatId, lines.join('\n'));
    },
    async check(chatId, _args, reply) {
      await reply(chatId, 'Refreshing library…');
      const updated = await refreshAllShows();
      await reply(chatId, `Refresh done (${updated.length} shows).`);
    },
    async downloads(chatId, _args, reply) {
      const items = downloadEngine.list();
      if (!items.length) {
        await reply(chatId, 'No downloads in queue.');
        return;
      }
      const lines = items.slice(0, 25).map((d) => {
        const pct = Math.round((d.progress || 0) * 100);
        const label =
          d.kind === 'movie'
            ? `${d.showName} (movie)`
            : `${d.showName} S${pad2(d.seasonNumber)}E${pad2(d.episodeNumber)}`;
        return `${label} — ${d.status} ${pct}% ${formatSpeed(d.downloadSpeed)}`;
      });
      await reply(chatId, lines.join('\n'));
    },
    async add(chatId, args, reply) {
      if (!args.trim()) {
        await reply(chatId, 'Usage: /add <show name>');
        return;
      }
      const results = await searchShowsMeta(args.trim());
      if (!results.length) {
        await reply(chatId, `No TVMaze results for “${args.trim()}”.`);
        return;
      }
      const best = results[0];
      const show = await addShowWithPolicy(best.id, 'manual');
      const caption = `<b>Added show</b>\n${escapeHtml(show.name)}`;
      const settings = getSettings();
      if (show.posterPath) {
        await telegramBot.notifyChat(settings, chatId, caption, show.posterPath);
      } else {
        await reply(chatId, `Added: ${show.name}`);
      }
      if (results.length > 1) {
        const others = results.slice(1, 5);
        await reply(chatId, `Other matches — tap to add:`, {
          reply_markup: {
            inline_keyboard: others.map((r) => [
              {
                text: `${r.name}${r.firstAirDate ? ` (${r.firstAirDate.slice(0, 4)})` : ''}`,
                callback_data: `addshow:${r.id}`,
              },
            ]),
          },
        });
      }
    },
    async addMovie(chatId, args, reply) {
      if (!args.trim()) {
        await reply(chatId, 'Usage: /add-movie <title>');
        return;
      }
      const results = await searchMoviesMeta(args.trim());
      if (!results.length) {
        await reply(chatId, `No movies found for “${args.trim()}”.`);
        return;
      }
      const best = results[0];
      const movie = await addMovieById(best.id);
      const year = movie.releaseYear ? ` (${movie.releaseYear})` : '';
      const caption = `<b>Added movie</b>\n${escapeHtml(movie.title)}${year}`;
      const settings = getSettings();
      if (movie.posterPath) {
        await telegramBot.notifyChat(settings, chatId, caption, movie.posterPath);
      } else {
        await reply(chatId, `Added: ${movie.title}${year}`);
      }
      if (results.length > 1) {
        const others = results.slice(1, 5);
        await reply(chatId, `Other matches — tap to add:`, {
          reply_markup: {
            inline_keyboard: others.map((r) => [
              {
                text: `${r.title}${r.releaseYear ? ` (${r.releaseYear})` : ''}`,
                callback_data: `addmovie:${r.id}`,
              },
            ]),
          },
        });
      }
    },
    async search(chatId, args, reply) {
      if (!args.trim()) {
        await reply(chatId, 'Usage: /search <title>');
        return;
      }
      const q = args.trim();
      const [shows, movies] = await Promise.all([searchShowsMeta(q), searchMoviesMeta(q)]);
      if (!shows.length && !movies.length) {
        await reply(chatId, `Nothing found for “${q}”.`);
        return;
      }
      const top = shows[0] || movies[0];
      const topPoster = top && 'posterUrl' in top ? top.posterUrl : null;
      const caption = [
        `<b>Search</b> ${escapeHtml(q)}`,
        shows[0] ? `TV: ${escapeHtml(shows[0].name)}` : '',
        movies[0] ? `Movie: ${escapeHtml(movies[0].title)}${movies[0].releaseYear ? ` (${movies[0].releaseYear})` : ''}` : '',
      ]
        .filter(Boolean)
        .join('\n');
      const settings = getSettings();
      if (topPoster) await telegramBot.notifyChat(settings, chatId, caption, topPoster);
      else await reply(chatId, caption.replace(/<[^>]+>/g, ''));
      const rows: Array<Array<{ text: string; callback_data: string }>> = [];
      for (const s of shows.slice(0, 3)) {
        rows.push([{ text: `TV · ${s.name}`, callback_data: `addshow:${s.id}` }]);
      }
      for (const m of movies.slice(0, 3)) {
        rows.push([
          {
            text: `Movie · ${m.title}${m.releaseYear ? ` (${m.releaseYear})` : ''}`,
            callback_data: `addmovie:${m.id}`,
          },
        ]);
      }
      if (rows.length) {
        await reply(chatId, 'Tap to add to the library:', {
          reply_markup: { inline_keyboard: rows },
        });
      }
    },
    async vpn(chatId, _args, reply) {
      const s = getSettings();
      const st = vpnManager.getStatus(s);
      await reply(
        chatId,
        [
          `VPN: ${s.vpnEnabled ? 'enabled' : 'off'}`,
          `State: ${st.state}${st.message ? ` — ${st.message}` : ''}`,
          `Require for torrents: ${s.vpnRequireForTorrents ? 'on' : 'off'}`,
          `Kill switch: ${st.killSwitch ? 'ON — torrents paused' : 'off'}`,
          st.bindAddress ? `Torrent bind: ${st.bindAddress}` : '',
        ]
          .filter(Boolean)
          .join('\n')
      );
    },
    async pause(chatId, _args, reply) {
      const items = downloadEngine.list().filter((d) => d.status === 'downloading' || d.status === 'queued');
      for (const d of items) downloadEngine.pause(d.id);
      pushDownloads({ persist: 'now' });
      await reply(chatId, items.length ? `Paused ${items.length} download(s).` : 'Nothing to pause.');
    },
    async resume(chatId, _args, reply) {
      try {
        assertVpnAllowsTorrents();
      } catch (e) {
        await reply(chatId, e instanceof Error ? e.message : String(e));
        return;
      }
      const items = downloadEngine.list().filter((d) => d.status === 'paused');
      for (const d of items) downloadEngine.resume(d.id);
      pushDownloads({ persist: 'now' });
      await reply(chatId, items.length ? `Resumed ${items.length} download(s).` : 'Nothing paused.');
    },
    async missing(chatId, _args, reply) {
      const lines: string[] = [];
      for (const s of getShows()) {
        for (const season of s.seasons || []) {
          for (const ep of season.episodes || []) {
            if (ep.status !== 'missing' && ep.status !== 'aired') continue;
            lines.push(`${s.name} S${pad2(ep.seasonNumber)}E${pad2(ep.episodeNumber)} — ${ep.name}`);
            if (lines.length >= 25) break;
          }
          if (lines.length >= 25) break;
        }
        if (lines.length >= 25) break;
      }
      await reply(chatId, lines.length ? lines.join('\n') : 'No missing/aired episodes.');
    },
    async request(chatId, args, reply, meta) {
      const raw = (args || '').trim();
      if (!raw) {
        await reply(
          chatId,
          'Usage:\n/request-show <name>\n/request-movie <name>'
        );
        return;
      }
      let mediaType: 'show' | 'movie' | null = null;
      let query = raw;
      const typed = raw.match(/^(show|tv|series|movie|film)\s+(.+)$/i);
      if (typed) {
        const kind = typed[1].toLowerCase();
        mediaType = kind === 'movie' || kind === 'film' ? 'movie' : 'show';
        query = typed[2].trim();
      }
      if (!query) {
        await reply(chatId, 'Please include a title after the type.');
        return;
      }
      if (!mediaType) {
        await reply(
          chatId,
          `Is “${query}” a show or a movie?\nUse:\n/request-show ${query}\nor\n/request-movie ${query}`
        );
        return;
      }

      if (mediaType === 'show') {
        const results = await searchShowsMeta(query);
        if (!results.length) {
          await reply(chatId, `No TV shows found for “${query}”.`);
          return;
        }
        const best = results[0];
        const year = best.firstAirDate ? Number(best.firstAirDate.slice(0, 4)) || null : null;
        const result = await submitPendingMediaRequest({
          mediaType: 'show',
          mediaId: best.id,
          title: best.name,
          year,
          overview: best.overview,
          posterUrl: best.posterUrl || null,
          requesterChatId: chatId,
          requesterName: meta?.fromName,
          source: 'telegram',
        });
        await reply(chatId, result.message);
        return;
      }

      const results = await searchMoviesMeta(query);
      if (!results.length) {
        await reply(chatId, `No movies found for “${query}”.`);
        return;
      }
      const best = results[0];
      const result = await submitPendingMediaRequest({
        mediaType: 'movie',
        mediaId: best.id,
        title: best.title,
        year: best.releaseYear,
        overview: best.overview,
        posterUrl: best.posterUrl || null,
        requesterChatId: chatId,
        requesterName: meta?.fromName,
        source: 'telegram',
      });
      await reply(chatId, result.message);
    },
    async myrequests(chatId, args, reply) {
      const settings = getSettings();
      const adminIds = parseChatIds(
        (settings.telegramAdminChatIds || '').trim() ||
          (settings.telegramAllowedChatIds || '').trim()
      );
      const chatToken = normalizeChatIdToken(String(chatId));
      const isAdmin = !!(chatToken && adminIds.has(chatToken));
      if (isAdmin && !(args || '').trim()) {
        const pending = getTelegramRequests()
          .filter((r) => r.status === 'pending')
          .slice(-20)
          .reverse();
        if (!pending.length) {
          await reply(chatId, 'No pending requests.');
          return;
        }
        await reply(chatId, pending.map(formatRequestLine).join('\n'));
        return;
      }
      const mine = getTelegramRequests()
        .filter((r) => r.requesterChatId === chatId)
        .slice(-15)
        .reverse();
      if (!mine.length) {
        await reply(chatId, 'You have no requests yet. Try /request-show <name>');
        return;
      }
      await reply(chatId, mine.map(formatRequestLine).join('\n'));
    },
    async approve(chatId, args, reply) {
      const id = (args || '').trim().split(/\s+/)[0];
      if (!id) {
        await reply(chatId, 'Usage: /approve <id>');
        return;
      }
      const result = await resolveTelegramRequest(id, 'approved', chatId);
      await reply(chatId, result.message);
    },
    async deny(chatId, args, reply) {
      const id = (args || '').trim().split(/\s+/)[0];
      if (!id) {
        await reply(chatId, 'Usage: /deny <id>');
        return;
      }
      const result = await resolveTelegramRequest(id, 'denied', chatId);
      await reply(chatId, result.message);
    },
    async callback(chatId, data, reply) {
      const raw = (data || '').trim();
      const addShow = /^addshow:(\d+)$/.exec(raw);
      if (addShow) {
        const show = await addShowWithPolicy(Number(addShow[1]), 'manual');
        const cap = `<b>Added show</b>\n${escapeHtml(show.name)}`;
        if (show.posterPath) await telegramBot.notifyChat(getSettings(), chatId, cap, show.posterPath);
        else await reply(chatId, `Added: ${show.name}`);
        return;
      }
      const addMovie = /^addmovie:(\d+)$/.exec(raw);
      if (addMovie) {
        const movie = await addMovieById(Number(addMovie[1]));
        const year = movie.releaseYear ? ` (${movie.releaseYear})` : '';
        const cap = `<b>Added movie</b>\n${escapeHtml(movie.title)}${year}`;
        if (movie.posterPath) await telegramBot.notifyChat(getSettings(), chatId, cap, movie.posterPath);
        else await reply(chatId, `Added: ${movie.title}${year}`);
        return;
      }
      const m = /^(approve|deny):(.+)$/.exec(raw);
      if (!m) {
        await reply(chatId, 'Unknown button action.');
        return;
      }
      const action = m[1] === 'approve' ? 'approved' : 'denied';
      const result = await resolveTelegramRequest(m[2], action, chatId);
      await reply(chatId, result.message);
    },
  });
  telegramBot.sync(getSettings());
  wireWebPortal();
}

function wireWebPortal() {
  webPortal.setDeps({
    getSettings,
    searchShows: async (query) => {
      const results = await searchShowsMeta(query);
      return results.map((r) => ({
        id: r.id,
        name: r.name,
        overview: r.overview,
        firstAirDate: r.firstAirDate,
        posterUrl: r.posterUrl || null,
      }));
    },
    searchMovies: async (query) => {
      const results = await searchMoviesMeta(query);
      return results.map((r) => ({
        id: r.id,
        title: r.title,
        overview: r.overview,
        releaseYear: r.releaseYear,
        posterUrl: r.posterUrl || null,
      }));
    },
    isInLibrary: (mediaType, mediaId) => {
      if (mediaType === 'show') return getShows().some((s) => s.tmdbId === mediaId);
      return getMovies().some((m) => m.tmdbId === mediaId);
    },
    submitRequest: async (input) =>
      submitPendingMediaRequest({
        ...input,
        requesterChatId: 0,
        source: 'web',
      }),
    listRequests: () => getTelegramRequests(),
    enrichRequests: (requests) => enrichTelegramRequests(requests),
    resolveRequest: async (id, action) => resolveTelegramRequest(id, action, 0),
  });
  webPortal.sync(ensureWebPortalSecrets(getSettings()));
  liveTv.sync(getSettings());
}


function musicRequestKey(title: string): number {
  let hash = 2166136261;
  const text = title.trim().toLowerCase();
  for (let i = 0; i < text.length; i += 1) {
    hash ^= text.charCodeAt(i);
    hash = Math.imul(hash, 16777619);
  }
  return (hash >>> 0) % 1_900_000_000 + 1;
}

async function submitPendingMediaRequest(input: {
  mediaType: 'show' | 'movie' | 'music';
  mediaId: number;
  title: string;
  year?: number | null;
  overview?: string;
  posterUrl?: string | null;
  requesterChatId: number;
  requesterName?: string;
  requesterClientId?: string;
  source: 'telegram' | 'web';
}): Promise<{ ok: boolean; message: string; request?: TelegramRequest; alreadyAvailable?: boolean }> {
  const existingShow =
    input.mediaType === 'show'
      ? getShows().find((s) => s.tmdbId === input.mediaId)
      : undefined;
  const existingMovie =
    input.mediaType === 'movie'
      ? getMovies().find((m) => m.tmdbId === input.mediaId)
      : undefined;
  if (existingShow) {
    return {
      ok: false,
      alreadyAvailable: true,
      message: `Already available in the library: ${existingShow.name}`,
    };
  }
  if (existingMovie) {
    return {
      ok: false,
      alreadyAvailable: true,
      message: `Already available in the library: ${existingMovie.title}`,
    };
  }

  const pendingDup = getTelegramRequests().find((r) => {
    if (r.status !== 'pending' || r.mediaType !== input.mediaType || r.mediaId !== input.mediaId) {
      return false;
    }
    if (input.source === 'web') {
      if (!input.requesterClientId) return false;
      return r.requesterClientId === input.requesterClientId;
    }
    return r.requesterChatId === input.requesterChatId;
  });
  if (pendingDup) {
    return {
      ok: false,
      message: `You already have a pending request: ${pendingDup.title} (${pendingDup.id})`,
    };
  }

  const req: TelegramRequest = {
    id: newTelegramRequestId(),
    mediaType: input.mediaType,
    mediaId: input.mediaId,
    title: input.title,
    year: input.year ?? null,
    overview: input.overview,
    posterUrl: input.posterUrl || null,
    requesterChatId: input.requesterChatId,
    requesterName: input.source === 'web' ? undefined : input.requesterName,
    requesterClientId: input.source === 'web' ? input.requesterClientId : undefined,
    status: 'pending',
    createdAt: new Date().toISOString(),
    source: input.source,
  };
  upsertTelegramRequest(req);
  emitRequestsChanged();
  activityLog.info('telegram', `New request: ${req.title}`, {
    id: req.id,
    mediaType: req.mediaType,
    source: req.source || '',
  });

  const typeLabel = input.mediaType === 'movie' ? 'Movie' : input.mediaType === 'music' ? 'Music' : 'TV show';
  const who =
    input.source === 'web'
      ? `Web${input.requesterClientId ? ` · ${input.requesterClientId.slice(0, 8)}` : ''}`
      : `${input.requesterName || '—'} (${input.requesterChatId})`;
  const adminText = [
    `<b>New ${input.source === 'web' ? 'web' : 'Telegram'} request</b>`,
    `${typeLabel}: <b>${escapeHtml(req.title)}</b>${req.year ? ` (${req.year})` : ''}`,
    req.overview ? escapeHtml(req.overview.slice(0, 280)) : '',
    `From: ${escapeHtml(who)}`,
    `Id: <code>${escapeHtml(req.id)}</code>`,
    `/approve ${req.id}   /deny ${req.id}`,
  ]
    .filter(Boolean)
    .join('\n');
  await telegramBot.notifyAdminChats(
    getSettings(),
    adminText,
    approveDenyKeyboard(req.id),
    req.posterUrl
  );

  return {
    ok: true,
    message: 'Request submitted, waiting for admin approval',
    request: req,
  };
}

const resolvingRequestIds = new Set<string>();

async function resolveTelegramRequest(
  id: string,
  action: 'approved' | 'denied',
  adminChatId: number
): Promise<{ ok: boolean; message: string }> {
  if (resolvingRequestIds.has(id)) {
    return { ok: false, message: `Request ${id} is already being processed.` };
  }
  resolvingRequestIds.add(id);
  try {
    return await resolveTelegramRequestInner(id, action, adminChatId);
  } finally {
    resolvingRequestIds.delete(id);
  }
}

async function resolveTelegramRequestInner(
  id: string,
  action: 'approved' | 'denied',
  adminChatId: number
): Promise<{ ok: boolean; message: string }> {
  const req = getTelegramRequest(id);
  if (!req) return { ok: false, message: `Unknown request id: ${id}` };
  if (req.status !== 'pending') {
    return { ok: false, message: `Request ${id} is already ${req.status}.` };
  }
  const settings = getSettings();

  if (action === 'denied') {
    activityLog.info('telegram', `Denied request: ${req.title}`, {
      id: req.id,
      mediaType: req.mediaType,
    });
    const updated: TelegramRequest = {
      ...req,
      status: 'denied',
      resolvedAt: new Date().toISOString(),
      resolvedByChatId: adminChatId,
    };
    upsertTelegramRequest(updated);
    emitRequestsChanged();
    try {
      await telegramBot.notifyChat(
        settings,
        req.requesterChatId,
        `<b>Denied</b>\n${escapeHtml(req.title)}`,
        req.posterUrl
      );
    } catch {
      // ignore notify failure
    }
    return { ok: true, message: `Denied ${req.title} (${req.id}).` };
  }

  // approve — only Telegram-notify when requester has a real chat id (web uses 0)
  const notifyCtx =
    req.requesterChatId && req.requesterChatId !== 0
      ? {
          notifyChatId: req.requesterChatId,
          telegramRequestId: req.id,
        }
      : {
          telegramRequestId: req.id,
        };
  try {
    activityLog.info('telegram', `Approved request: ${req.title}`, {
      id: req.id,
      mediaType: req.mediaType,
    });
    if (req.mediaType === 'music') {
      const updated: TelegramRequest = {
        ...req,
        status: 'approved',
        resolvedAt: new Date().toISOString(),
        resolvedByChatId: adminChatId,
      };
      upsertTelegramRequest(updated);
      emitRequestsChanged();
      addonHost.notifyMusicRequest(updated, 'approved');
      try {
        await telegramBot.notifyChat(
          settings,
          req.requesterChatId,
          `<b>Approved</b>\n${escapeHtml(req.title)}\nDownloading…`,
          req.posterUrl
        );
      } catch {
        // ignore
      }
      return { ok: true, message: `Approved music: ${req.title} — downloading…` };
    }

    if (req.mediaType === 'show') {
      const show = await addShowWithPolicy(req.mediaId, 'manual');
      // Kick off search+download with Telegram notify tags on each item.
      void autoDownloadForShows([show], notifyCtx);
      const updated: TelegramRequest = {
        ...req,
        status: 'approved',
        resolvedAt: new Date().toISOString(),
        resolvedByChatId: adminChatId,
        title: show.name || req.title,
        posterUrl: req.posterUrl || show.posterPath || null,
      };
      upsertTelegramRequest(updated);
      emitRequestsChanged();
      try {
        await telegramBot.notifyChat(
          settings,
          req.requesterChatId,
          `<b>Approved</b>\n${escapeHtml(show.name)}\nSearching / downloading…`,
          req.posterUrl || show.posterPath
        );
      } catch {
        // ignore
      }
      return { ok: true, message: `Approved TV: ${show.name} — searching/downloading…` };
    }

    const movie = await addMovieById(req.mediaId);
    let started = false;
    try {
      started = await autoDownloadMovie(movie, notifyCtx);
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      notify(`Telegram approve download failed: ${msg}`, 'warn');
    }
    const updated: TelegramRequest = {
      ...req,
      status: 'approved',
      resolvedAt: new Date().toISOString(),
      resolvedByChatId: adminChatId,
      title: movie.title || req.title,
      posterUrl: req.posterUrl || movie.posterPath || null,
    };
    upsertTelegramRequest(updated);
    emitRequestsChanged();
    try {
      await telegramBot.notifyChat(
        settings,
        req.requesterChatId,
        `<b>Approved</b>\n${escapeHtml(movie.title)}${movie.releaseYear ? ` (${movie.releaseYear})` : ''}\n${started ? 'Download started.' : 'Added to library.'}`,
        req.posterUrl || movie.posterPath
      );
    } catch {
      // ignore
    }
    return {
      ok: true,
      message: started
        ? `Approved movie: ${movie.title} — download started.`
        : `Approved movie: ${movie.title} — added to library (no torrent found yet).`,
    };
  } catch (err) {
    const message = err instanceof Error ? err.message : String(err);
    return { ok: false, message: `Approve failed: ${message}` };
  }
}

async function startPickedEpisode(payload: {
  tmdbId: number;
  season: number;
  episode: number;
  episodeTitle?: string;
  magnet: string;
  candidates?: TorrentCandidate[];
  ignoreMinSize?: boolean;
  sourceTorrentPath?: string;
}) {
  assertVpnAllowsTorrents();
  const settings = getSettings();
  const show = getShows().find((s) => s.tmdbId === payload.tmdbId);
  if (!show) throw new Error('Show not found');
  const triedList = loadTriedForEpisode(payload.tmdbId, payload.season, payload.episode);
  const candidates = payload.candidates?.length
    ? toCandidates(payload.candidates)
    : toCandidates([{ magnet: payload.magnet }]);
  const preferred = (show.preferredResolution || settings.defaultResolution) as Resolution;
  const episodeTitle = payload.episodeTitle || '';
  const item = await downloadEngine.start({
    magnet: payload.magnet,
    show: showForDownload(show, payload.season),
    libraryRoot: tvRoots(settings)[0] || settings.libraryRoot,
    seasonNumber: payload.season,
    episodeNumber: payload.episode,
    episodeTitle,
    candidates,
    triedInfoHashes: triedList,
    quality: qualityRulesForPick(qualityRules('episode', preferred, show), payload.ignoreMinSize),
    sourceTorrentPath: payload.sourceTorrentPath,
  });
  const startHash = item?.infoHash || extractInfoHash(payload.magnet) || '';
  const startTitle = item?.name || episodeTitle || show.name;
  activityLog.info(
    'download',
    `Start (manual): ${describeTorrentChoice(
      {
        title: startTitle,
        magnet: payload.magnet,
        infoHash: startHash,
        resolution: detectResolution(startTitle),
      },
      {
        preferred,
        triedSkipped: triedList.length,
        healthyCount: candidates.length,
        mode: 'manual',
      }
    )}`,
    { S: payload.season, E: payload.episode, infoHash: shortInfoHash(startHash) || startHash }
  );
  pushDownloads({ persist: 'now' });
  return item;
}

async function startPickedMovie(payload: {
  tmdbId: number;
  magnet: string;
  candidates?: TorrentCandidate[];
  ignoreMinSize?: boolean;
  sourceTorrentPath?: string;
}) {
  assertVpnAllowsTorrents();
  const settings = getSettings();
  const movie = getMovies().find((m) => m.tmdbId === payload.tmdbId);
  if (!movie) throw new Error('Movie not found');
  const mRoots = movieRoots(settings);
  if (!mRoots.length) throw new Error('Set a movie library folder in Settings');
  const triedList = loadTriedForMovie(payload.tmdbId);
  const candidates = payload.candidates?.length
    ? toCandidates(payload.candidates)
    : toCandidates([{ magnet: payload.magnet }]);
  const preferred = (movie.preferredResolution ||
    settings.defaultMovieResolution ||
    settings.defaultResolution) as Resolution;
  const item = await downloadEngine.startMovie({
    magnet: payload.magnet,
    movie: movieForDownload(movie),
    movieLibraryRoot: mRoots[0],
    candidates,
    triedInfoHashes: triedList,
    quality: qualityRulesForPick(qualityRules('movie', preferred), payload.ignoreMinSize),
    sourceTorrentPath: payload.sourceTorrentPath,
  });
  const startHash = item?.infoHash || extractInfoHash(payload.magnet) || '';
  const startTitle = item?.name || movie.title;
  activityLog.info(
    'download',
    `Start movie (manual): ${describeTorrentChoice(
      {
        title: startTitle,
        magnet: payload.magnet,
        infoHash: startHash,
        resolution: detectResolution(startTitle),
      },
      {
        preferred,
        triedSkipped: triedList.length,
        healthyCount: candidates.length,
        mode: 'manual',
      }
    )}`,
    { infoHash: shortInfoHash(startHash) || startHash }
  );
  upsertMovie(withMovieLocalStatus(movie));
  pushDownloads({ persist: 'now' });
  emitMoviesChanged();
  return item;
}

function registerIpc() {
  ipcMain.handle('settings:get', () => getSettings());
  ipcMain.handle('settings:set', (_e, partial: Partial<AppSettings> & { webPortalAdminPassword?: string }) => {
    const incoming = { ...(partial || {}) } as Partial<AppSettings> & {
      webPortalAdminPassword?: string;
    };
    const plainPassword =
      typeof incoming.webPortalAdminPassword === 'string'
        ? incoming.webPortalAdminPassword
        : undefined;
    delete incoming.webPortalAdminPassword;

    if (plainPassword && plainPassword.length > 0) {
      incoming.webPortalAdminPasswordHash = hashWebPortalPassword(plainPassword);
    }
    if (incoming.webPortalAdminPasswordHash === '') {
      delete incoming.webPortalAdminPasswordHash;
    }

    if (incoming.webPortalEnabled && !(getSettings().webPortalSessionSecret || '').trim()) {
      incoming.webPortalSessionSecret = randomBytes(24).toString('hex');
    }
    if (incoming.webPortalPort != null) {
      const n = Number(incoming.webPortalPort);
      incoming.webPortalPort = Number.isFinite(n) ? Math.max(1, Math.min(65535, Math.floor(n))) : 8787;
    }
    if (incoming.mcpPort != null) {
      const n = Number(incoming.mcpPort);
      incoming.mcpPort = Number.isFinite(n) ? Math.max(1, Math.min(65535, Math.floor(n))) : 47321;
    }
    if (typeof incoming.mcpToken === 'string') {
      const token = incoming.mcpToken.trim().slice(0, 200);
      if (token.length >= 16) incoming.mcpToken = token;
      else delete incoming.mcpToken;
    }
    if (incoming.webPortalBind != null && incoming.webPortalBind !== 'lan') {
      incoming.webPortalBind = 'localhost';
    }
    if (incoming.liveTvPort != null) {
      const n = Number(incoming.liveTvPort);
      incoming.liveTvPort = Number.isFinite(n) ? Math.max(1, Math.min(65535, Math.floor(n))) : 34400;
    }
    if (incoming.liveTvBind != null && incoming.liveTvBind !== 'localhost') {
      incoming.liveTvBind = 'lan';
    }
    if (incoming.liveTvTuners != null) {
      const n = Number(incoming.liveTvTuners);
      incoming.liveTvTuners = Number.isFinite(n) ? Math.max(1, Math.min(16, Math.floor(n))) : 3;
    }
    if (incoming.liveTvBufferMode != null && incoming.liveTvBufferMode !== 'off' && incoming.liveTvBufferMode !== 'ffmpeg') {
      incoming.liveTvBufferMode = 'memory';
    }
    if (incoming.liveTvFakeEpgMinutes != null) {
      const n = Number(incoming.liveTvFakeEpgMinutes);
      incoming.liveTvFakeEpgMinutes = [30, 60, 120].includes(n) ? n : 60;
    }
    if (incoming.liveTvFakeEpgDays != null) {
      const n = Number(incoming.liveTvFakeEpgDays);
      incoming.liveTvFakeEpgDays = Number.isFinite(n) ? Math.max(1, Math.min(7, Math.floor(n))) : 2;
    }
    const prevChannel = getSettings().updateChannel === 'beta' ? 'beta' : 'stable';
    if (incoming.updateChannel != null) {
      incoming.updateChannel = incoming.updateChannel === 'beta' ? 'beta' : 'stable';
    }

    const next = setSettings(incoming);
    if (next.updateChannel !== prevChannel) {
      updateState.available = false;
      updateState.downloaded = false;
      updateState.progress = null;
      updateState.error = null;
      updateState.channel = next.updateChannel;
      updateState.message =
        next.updateChannel === 'beta'
          ? 'Beta channel (Rust) enabled — click Check for updates'
          : 'Stable channel selected — click Check for updates';
      configureUpdaterFeed();
      pushUpdateStatus();
    }
    activityLog.info('settings', 'Settings saved', {
      keys: summarizeSettingsKeys(incoming as Record<string, unknown>),
    });
    applySettingsSideEffects(next);
    const saved = getSettings();
    mainWindow?.webContents.send('settings:changed', saved);
    return saved;
  });

  ipcMain.handle('dialog:pickFolder', async () => {
    const res = await dialog.showOpenDialog(mainWindow!, {
      properties: ['openDirectory', 'createDirectory'],
    });
    if (res.canceled || !res.filePaths[0]) return null;
    return res.filePaths[0];
  });

  ipcMain.handle('tmdb:search', async (_e, query: string) => {
    // Off main: metadata worker. Yield first so we never share a turn with progress flush.
    await new Promise<void>((r) => setImmediate(r));
    return searchShowsMeta(query || '');
  });

  ipcMain.handle('library:list', async () => {
    // Lightweight grid: no per-episode disk scans / no season trees.
    // Yield once so we never block a progress flush turn on huge libraries.
    await new Promise<void>((r) => setImmediate(r));
    return listShowSummaries();
  });

  ipcMain.handle('library:get', async (_e, tmdbId: number) => {
    await new Promise<void>((r) => setImmediate(r));
    const settings = getSettings();
    const show = getShows().find((s) => s.tmdbId === tmdbId);
    if (!show) return null;
    return applyLocalStatuses(
      show,
      settings.libraryRoot,
      downloadingKeys(),
      tvRoots(settings),
      episodeMetaMaps()
    );
  });

  ipcMain.handle('library:preview', async (_e, mazeId: number) => {
    const id = Number(mazeId);
    if (!Number.isFinite(id) || id <= 0) throw new Error('Unknown show');
    const settings = getSettings();
    const existing = getShows().find((s) => s.tmdbId === id);
    if (existing) {
      return applyLocalStatuses(
        existing,
        settings.libraryRoot,
        downloadingKeys(),
        tvRoots(settings),
        episodeMetaMaps()
      );
    }
    return fetchShowDetail(
      id,
      settings.libraryRoot || '',
      undefined,
      downloadingKeys(),
      tvRoots(settings),
      episodeMetaMaps()
    );
  });

  ipcMain.handle('library:add', async (_e, mazeId: number, policy?: AddShowPolicy) => {
    const show = await addShowWithPolicy(mazeId, policy || 'manual');
    activityLog.info('library', `Added show: ${show?.name || mazeId}`, {
      mazeId,
      policy: policy || 'manual',
    });
    return show;
  });

  // Manual folder mass-import (never auto-runs)
  ipcMain.handle('library:scanPreview', async (_e, scope: LibraryScanScope) => {
    const settings = getSettings();
    libraryScanInFlight += 1;
    activityLog.info('library', `Folder scan preview (${scope || 'both'})`);
    try {
    const { preview, usedWorker } = await scanPreviewViaPool({
      scope: scope || 'both',
      tvRoots: tvRoots(settings),
      movieRoots: movieRoots(settings),
      shows: getShows(),
      movies: getMovies(),
      onProgress: (p) => {
        mainWindow?.webContents.send('library:scanProgress', {
          current: p.current,
          total: p.total,
          phase: 'scanning',
          label: p.label || '',
        });
      },
    });
    activityLog.info(
      'library',
      `Folder scan preview done: ${preview?.candidates?.length || 0} candidate(s)`,
      { worker: usedWorker ? 'library-worker' : 'main-fallback' }
    );
    return preview;
    } finally {
      libraryScanInFlight = Math.max(0, libraryScanInFlight - 1);
    }
  });

  ipcMain.handle('library:scanImport', async (_e, items: FolderScanImportItem[]) => {
    const selected = (items || []).filter((i) => i.selected && i.matchId);
    libraryScanInFlight += 1;
    activityLog.info('library', `Folder scan import start: ${selected.length} selected`);
    try {
    const result = await runFolderScanImport(items || []);
    activityLog.info(
      'library',
      `Folder scan import done: added ${result.added}, skipped ${result.skipped}, failed ${result.failed}`
    );
    return result;
    } finally {
      libraryScanInFlight = Math.max(0, libraryScanInFlight - 1);
    }
  });



  ipcMain.handle('library:remove', (_e, tmdbId: number) => {
    const show = getShows().find((s) => s.tmdbId === tmdbId);
    removeShow(tmdbId);
    activityLog.info('library', `Removed show: ${show?.name || tmdbId}`, { mazeId: tmdbId });
  });

  ipcMain.handle('library:bulkUpdate', (_e, tmdbIds: number[], partial: Partial<Show>) => {
    const ids = Array.isArray(tmdbIds) ? tmdbIds.map(Number).filter((n) => Number.isFinite(n)) : [];
    const shows = getShows();
    let n = 0;
    for (const id of ids) {
      const idx = shows.findIndex((s) => s.tmdbId === id);
      if (idx < 0) continue;
      const merged: Show = { ...shows[idx], ...partial, tmdbId: id };
      for (const key of [
        'preferredResolution',
        'minimumResolution',
        'minSizeMb720p',
        'minSizeMb1080p',
        'minSizeMb2160p',
        'libraryPath',
      ] as const) {
        if (key in partial && (partial as any)[key] == null) {
          delete (merged as any)[key];
        }
      }
      shows[idx] = merged;
      upsertShow(shows[idx]);
      n += 1;
    }
    if (n) emitLibraryChanged();
    if (n && 'monitored' in partial) {
      activityLog.info(
        'monitor',
        `${partial.monitored === false ? 'Paused' : 'Resumed'} monitoring for ${n} show(s)`
      );
    } else if (n) {
      activityLog.info('library', `Bulk updated ${n} show(s)`, {
        keys: Object.keys(partial || {}).join(','),
      });
    }
    return { updated: n };
  });

  ipcMain.handle('library:bulkRemove', (_e, tmdbIds: number[]) => {
    const ids = new Set(
      (Array.isArray(tmdbIds) ? tmdbIds : []).map(Number).filter((n) => Number.isFinite(n))
    );
    let n = 0;
    for (const id of ids) {
      const before = getShows().length;
      removeShow(id);
      if (getShows().length < before) n += 1;
    }
    if (n) {
      activityLog.info('library', `Bulk removed ${n} show(s)`);
      emitLibraryChanged();
    }
    return { removed: n };
  });

  /** Mark missing/aired episodes as ignored (or missing) across many shows — whole-show status bulk. */
  ipcMain.handle(
    'library:bulkSetMissingStatus',
    (_e, tmdbIds: number[], status: EpisodeOverrideStatus) => {
      const allowed: EpisodeOverrideStatus[] = ['missing', 'ignored'];
      if (!allowed.includes(status)) throw new Error(`Invalid bulk status: ${status}`);
      const ids = new Set(
        (Array.isArray(tmdbIds) ? tmdbIds : []).map(Number).filter((n) => Number.isFinite(n))
      );
      const entries: Record<string, EpisodeOverrideStatus> = {};
      for (const show of getShows()) {
        if (!ids.has(show.tmdbId)) continue;
        for (const season of show.seasons || []) {
          for (const ep of season.episodes || []) {
            if (status === 'ignored') {
              if (ep.status === 'missing' || ep.status === 'aired') {
                entries[episodeKey(show.tmdbId, ep.seasonNumber, ep.episodeNumber)] = 'ignored';
              }
            } else if (status === 'missing') {
              if (ep.status === 'ignored') {
                entries[episodeKey(show.tmdbId, ep.seasonNumber, ep.episodeNumber)] = 'missing';
              }
            }
          }
        }
      }
      if (Object.keys(entries).length) {
        setEpisodeOverridesBulk(entries);
        for (const show of getShows()) {
          if (!ids.has(show.tmdbId)) continue;
          upsertShow(withLocalStatuses(show));
        }
        emitLibraryChanged();
      }
      return { updated: Object.keys(entries).length };
    }
  );

  ipcMain.handle('library:update', (_e, tmdbId: number, partial: Partial<Show>) => {
    const shows = getShows();
    const idx = shows.findIndex((s) => s.tmdbId === tmdbId);
    if (idx < 0) throw new Error('Show not found');
    const merged: Show = { ...shows[idx], ...partial, tmdbId };
    // Explicit undefined from UI = clear per-show override (use global).
    for (const key of [
      'preferredResolution',
      'minimumResolution',
      'minSizeMb720p',
      'minSizeMb1080p',
      'minSizeMb2160p',
      'libraryPath',
    ] as const) {
      if (key in partial && (partial as any)[key] == null) {
        delete (merged as any)[key];
      }
    }
    shows[idx] = merged;
    upsertShow(shows[idx]);
    if ('monitored' in partial) {
      activityLog.info(
        'monitor',
        `${partial.monitored === false ? 'Paused' : 'Resumed'} monitoring: ${merged.name}`,
        { mazeId: tmdbId }
      );
    } else {
      activityLog.info('library', `Updated show: ${merged.name}`, {
        keys: Object.keys(partial || {}).join(','),
      });
    }
    return shows[idx];
  });

  ipcMain.handle('library:refresh', async (_e, tmdbId: number) => {
    const show = getShows().find((s) => s.tmdbId === tmdbId);
    if (!show) throw new Error('Show not found');
    activityLog.info('library', `Refresh show: ${show.name}`, { mazeId: tmdbId });
    const updated = await refreshOne(show);
    await autoDownloadForShows([updated]);
    emitLibraryChanged();
    return updated;
  });

  ipcMain.handle('library:refreshAll', async () => {
    activityLog.info('library', 'Refresh all shows (manual)');
    const alreadyRunning = !!refreshAllInFlight;
    // Return quickly — work continues on main with yields; progress/done via events.
    // Telegram / scheduled callers still await refreshAllShows() directly.
    const work = refreshAllShows();
    void work.catch((err) => {
      const msg = err instanceof Error ? err.message : String(err);
      activityLog.warn('library', `Refresh all failed: ${msg}`);
      mainWindow?.webContents.send('library:refreshAllDone', { ok: false, error: msg });
    });
    return { ok: true, started: !alreadyRunning, alreadyRunning };
  });

  ipcMain.handle('library:calendar', (_e, from: string, to: string) => listCalendarEpisodes(from, to));

  ipcMain.handle('addons:catalog', () => addonHost.getCatalog());
  ipcMain.handle('addons:installed', () => addonHost.listInstalled());
  ipcMain.handle('addons:pages', () => addonHost.listPages());
  ipcMain.handle('addons:installStore', (_e, id: string) => addonHost.installFromStore(String(id || '')));
  ipcMain.handle('addons:installFile', () => addonHost.installFromDialog());
  ipcMain.handle('addons:setEnabled', (_e, id: string, enabled: boolean) =>
    addonHost.setEnabled(String(id || ''), !!enabled)
  );
  ipcMain.handle('addons:remove', (_e, id: string) => addonHost.removeAddon(String(id || '')));
  ipcMain.handle('addons:action', (_e, addonId: string, action: string, payload: unknown) =>
    addonHost.handleAddonAction(String(addonId || ''), String(action || ''), payload)
  );
  ipcMain.handle('addons:settings', () => addonHost.listSettingSections());
  ipcMain.handle('addons:setSetting', (_e, addonId: string, fieldId: string, value: string) =>
    addonHost.setAddonSetting(String(addonId || ''), String(fieldId || ''), String(value || ''))
  );
  ipcMain.handle('addons:settingAction', (_e, addonId: string, fieldId: string) =>
    addonHost.runSettingAction(String(addonId || ''), String(fieldId || ''))
  );

  ipcMain.handle(
    'library:setEpisodeStatus',
    (
      _e,
      tmdbId: number,
      season: number,
      episode: number,
      status: EpisodeOverrideStatus
    ) => {
      const show = getShows().find((s) => s.tmdbId === tmdbId);
      if (!show) throw new Error('Show not found');
      const allowed: EpisodeOverrideStatus[] = ['missing', 'downloaded', 'ignored', 'upcoming'];
      if (!allowed.includes(status)) {
        throw new Error(`Invalid status: ${status}`);
      }
      const epLabel = `${show.name} S${pad2(season)}E${pad2(episode)}`;
      let hadDownloaded = false;
      for (const s of show.seasons || []) {
        for (const ep of s.episodes || []) {
          if (ep.seasonNumber === season && ep.episodeNumber === episode) {
            if (ep.localPath || ep.status === 'downloaded') hadDownloaded = true;
          }
        }
      }
      setEpisodeOverride(tmdbId, season, episode, status);
      activityLog.info('library', `Episode status: ${epLabel} → ${status}`);
      if (status === 'ignored') {
        if (hadDownloaded) {
          activityLog.info(
            'library',
            `Ignored overrides downloaded: ${epLabel} (file on disk kept; auto paths skipped)`
          );
        }
        const cancelled = cancelActiveDownloadsForEpisode(
          tmdbId,
          season,
          episode,
          'ignored by user'
        );
        if (cancelled) {
          activityLog.info(
            'library',
            `Cancelled ${cancelled} active download(s) for ignored episode: ${epLabel}`
          );
        }
      }
      const updated = withLocalStatuses(show);
      upsertShow(updated);
      emitLibraryChanged();
      return updated;
    }
  );

  ipcMain.handle(
    'library:setSeasonStatus',
    (_e, tmdbId: number, season: number, status: EpisodeOverrideStatus) => {
      const show = getShows().find((s) => s.tmdbId === tmdbId);
      if (!show) throw new Error('Show not found');
      const allowed: EpisodeOverrideStatus[] = ['missing', 'downloaded', 'ignored', 'upcoming'];
      if (!allowed.includes(status)) {
        throw new Error(`Invalid status: ${status}`);
      }
      const seasonObj = show.seasons.find((s) => s.seasonNumber === season);
      if (!seasonObj) throw new Error(`Season ${season} not found`);
      const entries: Record<string, EpisodeOverrideStatus> = {};
      let overriddenDownloaded = 0;
      let cancelled = 0;
      for (const ep of seasonObj.episodes || []) {
        entries[episodeKey(tmdbId, ep.seasonNumber, ep.episodeNumber)] = status;
        if (status === 'ignored' && (ep.localPath || ep.status === 'downloaded')) {
          overriddenDownloaded += 1;
        }
      }
      if (Object.keys(entries).length) {
        setEpisodeOverridesBulk(entries);
      }
      if (status === 'ignored') {
        for (const ep of seasonObj.episodes || []) {
          cancelled += cancelActiveDownloadsForEpisode(
            tmdbId,
            ep.seasonNumber,
            ep.episodeNumber,
            'ignored by user (season bulk)'
          );
        }
        if (overriddenDownloaded) {
          activityLog.info(
            'library',
            `Ignored overrides downloaded: ${show.name} S${pad2(season)} (${overriddenDownloaded} ep(s) with file on disk; auto paths skipped)`
          );
        }
        if (cancelled) {
          activityLog.info(
            'library',
            `Cancelled ${cancelled} active download(s) for ignored season: ${show.name} S${pad2(season)}`
          );
        }
      }
      const updated = withLocalStatuses(show);
      upsertShow(updated);
      emitLibraryChanged();
      activityLog.info(
        'library',
        `Season status: ${show.name} S${pad2(season)} → ${status} (${Object.keys(entries).length} eps)`
      );
      notify(
        `Season ${season}: set ${Object.keys(entries).length} episode(s) to ${status}`,
        'ok'
      );
      return updated;
    }
  );

  ipcMain.handle('search:episode', async (_e, tmdbId: number, season: number, episode: number) => {
    const settings = getSettings();
    const show = getShows().find((s) => s.tmdbId === tmdbId);
    if (!show) throw new Error('Show not found');
    const preferred = (show.preferredResolution || settings.defaultResolution) as Resolution;
    const sources = enabledTorrentSourceIds(settings);
    activityLog.info('search', `Episode search start: ${show.name} S${pad2(season)}E${pad2(episode)}`, {
      preferred,
      sources: sources.join(',') || '(none)',
    });
    let airDate: string | null | undefined;
    for (const seasonObj of show.seasons || []) {
      const ep = (seasonObj.episodes || []).find(
        (e) => e.seasonNumber === season && e.episodeNumber === episode
      );
      if (ep) {
        airDate = ep.airDate;
        break;
      }
    }
    const res = await searchEpisodeTorrents(settings, show.name, season, episode, preferred, {
      imdbId: show.imdbId,
      mazeId: show.tmdbId,
      airDate,
    });
    activityLog.info(
      'search',
      `Episode search done: ${show.name} S${pad2(season)}E${pad2(episode)} — ${res.results?.length || 0} result(s)`,
      {
        sourcesHit: sourcesInResults(res.results),
        dateFiltered: res.dateFiltered || 0,
        blockFiltered: res.blockFiltered || 0,
        error: res.error || '',
      }
    );
    if (res.blockFiltered && res.blockFiltered > 0) {
      activityLog.info(
        'search',
        `Dropped ${res.blockFiltered} TV torrent(s) matching the block list for ${show.name} S${pad2(season)}E${pad2(episode)}`
      );
    }
    if (res.dateFiltered && res.dateFiltered > 0) {
      activityLog.info(
        'search',
        `Dropped ${res.dateFiltered} pre-air torrent(s) for ${show.name} S${pad2(season)}E${pad2(episode)}`
      );
    }
    // Partial source errors are returned in res.error but must not wipe other results
    if (res.error && !res.results.length) {
      activityLog.warn('search', res.error);
    }
    return res;
  });

  ipcMain.handle(
    'download:start',
    async (
      _e,
      payload: {
        tmdbId: number;
        season: number;
        episode: number;
        episodeTitle: string;
        magnet: string;
        candidates?: TorrentCandidate[];
        ignoreMinSize?: boolean;
      }
    ) => startPickedEpisode(payload)
  );

  ipcMain.handle('download:addManual', async (_e, payload: { magnet?: string; torrentPath?: string }) => {
    assertVpnAllowsTorrents();
    const torrentPath = String(payload?.torrentPath || '').trim();
    let magnet = String(payload?.magnet || '').trim();
    let name = '';
    if (torrentPath) {
      if (!fs.existsSync(torrentPath)) throw new Error('That torrent file was not found');
      const parsed = readTorrentFile(torrentPath);
      magnet = parsed.magnet;
      name = parsed.name;
    } else {
      if (!/^magnet:\?/i.test(magnet)) throw new Error('Paste a magnet link that starts with magnet:?');
      name = magnetDisplayName(magnet);
    }
    let matched = matchManualTorrent(name, getShows(), getMovies());
    if (matched.kind === 'lookup-movie') {
      const found = await searchMoviesMeta(matched.title);
      const hit = pickMovieHit(found, matched.title, matched.year);
      if (!hit) {
        const label = matched.year ? `${matched.title} (${matched.year})` : matched.title;
        throw new Error(`Could not find a movie called “${label}”.`);
      }
      const movie = await addMovieById(hit.id);
      matched = { kind: 'movie', movie };
    } else if (matched.kind === 'lookup-show') {
      const found = await searchShowsMeta(matched.title);
      const hit = pickShowHit(found, matched.title);
      if (!hit) throw new Error(`Could not find a show called “${matched.title}”.`);
      const show = await addShowWithPolicy(hit.id, 'manual');
      matched = {
        kind: 'episode',
        show,
        season: matched.season,
        episode: matched.episode,
        episodeTitle: episodeTitleFromShow(show, matched.season, matched.episode),
      };
    }
    if (matched.kind === 'episode') {
      const settings = getSettings();
      if (!(tvRoots(settings)[0] || settings.libraryRoot)) {
        throw new Error('Set a TV library folder in Settings');
      }
      const item = await startPickedEpisode({
        tmdbId: matched.show.tmdbId,
        season: matched.season,
        episode: matched.episode,
        episodeTitle: matched.episodeTitle,
        magnet,
        ignoreMinSize: true,
        sourceTorrentPath: torrentPath || undefined,
      });
      return {
        id: item.id,
        kind: 'episode',
        name: `${matched.show.name} S${pad2(matched.season)}E${pad2(matched.episode)}`,
      };
    }
    const item = await startPickedMovie({
      tmdbId: matched.movie.tmdbId,
      magnet,
      ignoreMinSize: true,
      sourceTorrentPath: torrentPath || undefined,
    });
    return { id: item.id, kind: 'movie', name: matched.movie.title };
  });

  ipcMain.handle('download:list', () => downloadEngine.list());
  ipcMain.handle('download:pause', (_e, id: string) => {
    const item = downloadEngine.list().find((d) => d.id === id);
    downloadEngine.pause(id);
    activityLog.info('download', `Pause: ${item?.name || id}`, {
      reason: 'user pause',
      infoHash: shortInfoHash(item?.infoHash || item?.magnet) || item?.infoHash || '',
    });
    pushDownloads({ persist: 'now' });
  });
  ipcMain.handle('download:resume', (_e, id: string) => {
    assertVpnAllowsTorrents();
    const item = downloadEngine.list().find((d) => d.id === id);
    downloadEngine.resume(id);
    activityLog.info('download', `Resume: ${item?.name || id}`, {
      reason: 'user resume',
      infoHash: shortInfoHash(item?.infoHash || item?.magnet) || item?.infoHash || '',
    });
    pushDownloads({ persist: 'now' });
  });
  ipcMain.handle('download:cancel', (_e, id: string) => {
    const item = downloadEngine.list().find((d) => d.id === id);
    if (item) rememberTriedFromItem(item);
    downloadEngine.cancel(id);
    activityLog.info('download', `Cancel: ${item?.name || id}`, {
      reason: 'user cancel',
      infoHash: shortInfoHash(item?.infoHash || item?.magnet) || item?.infoHash || '',
    });
    pushDownloads({ persist: 'now' });
  });



  ipcMain.handle('tmdb:searchMovies', async (_e, query: string) => {
    await new Promise<void>((r) => setImmediate(r));
    return searchMoviesMeta(query || '');
  });

  ipcMain.handle('movies:list', async () => {
    await new Promise<void>((r) => setImmediate(r));
    const downloading = downloadingMovieIds();
    // Grid uses stored status — no per-folder disk scan (that happens on movie detail / refresh).
    return getMovies().map((m) => ({
      ...m,
      status: downloading.has(m.tmdbId) ? 'downloading' : m.status,
    }));
  });

  ipcMain.handle('movies:get', async (_e, tmdbId: number) => {
    await new Promise<void>((r) => setImmediate(r));
    const movie = getMovies().find((m) => m.tmdbId === tmdbId);
    if (!movie) return null;
    return withMovieLocalStatus(movie);
  });

  ipcMain.handle('movies:preview', async (_e, tmdbId: number) => {
    const id = Number(tmdbId);
    if (!Number.isFinite(id) || id <= 0) throw new Error('Unknown movie');
    const existing = getMovies().find((m) => m.tmdbId === id);
    if (existing) return withMovieLocalStatus(existing);
    const settings = getSettings();
    return fetchMovieDetail(
      id,
      settings.movieLibraryRoot || '',
      null,
      downloadingMovieIds(),
      movieRoots(settings)
    );
  });

  ipcMain.handle('media:trailer', async (_e, imdbId: string) => {
    const raw = String(imdbId || '').trim();
    if (!/^(?:tt)?\d+$/i.test(raw)) return { url: null as string | null };
    try {
      const url = await fetchTrailer(raw);
      return { url };
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      activityLog.warn('library', `Trailer lookup failed: ${msg}`);
      throw err;
    }
  });

  ipcMain.handle('movies:add', async (_e, tmdbId: number) => {
    const settings = getSettings();
    if (!movieRoots(settings).length) {
      throw new Error('Set a movie library folder in Settings before adding movies');
    }
    const existing = getMovies().find((m) => m.tmdbId === tmdbId);
    const movie = await fetchMovieDetail(
      tmdbId,
      settings.movieLibraryRoot,
      existing,
      downloadingMovieIds(),
      movieRoots(settings)
    );
    upsertMovie(movie);
    activityLog.info('library', `Added movie: ${movie.title}`, { tmdbId });
    emitMoviesChanged();
    return withMovieLocalStatus(movie);
  });

  ipcMain.handle('movies:remove', (_e, tmdbId: number) => {
    const movie = getMovies().find((m) => m.tmdbId === tmdbId);
    removeMovie(tmdbId);
    activityLog.info('library', `Removed movie: ${movie?.title || tmdbId}`, { tmdbId });
    emitMoviesChanged();
    return getMovies().map((m) => withMovieLocalStatus(m));
  });

  ipcMain.handle('movies:bulkUpdate', (_e, tmdbIds: number[], partial: Partial<Movie>) => {
    const ids = Array.isArray(tmdbIds) ? tmdbIds.map(Number).filter((n) => Number.isFinite(n)) : [];
    const movies = getMovies();
    let n = 0;
    for (const id of ids) {
      const idx = movies.findIndex((m) => m.tmdbId === id);
      if (idx < 0) continue;
      movies[idx] = { ...movies[idx], ...partial, tmdbId: id };
      upsertMovie(movies[idx]);
      n += 1;
    }
    if (n) emitMoviesChanged();
    if (n && 'monitored' in partial) {
      activityLog.info(
        'monitor',
        `${partial.monitored === false ? 'Paused' : 'Resumed'} monitoring for ${n} movie(s)`
      );
    } else if (n) {
      activityLog.info('library', `Bulk updated ${n} movie(s)`, {
        keys: Object.keys(partial || {}).join(','),
      });
    }
    return { updated: n };
  });

  ipcMain.handle('movies:bulkRemove', (_e, tmdbIds: number[]) => {
    const ids = new Set(
      (Array.isArray(tmdbIds) ? tmdbIds : []).map(Number).filter((n) => Number.isFinite(n))
    );
    let n = 0;
    for (const id of ids) {
      const before = getMovies().length;
      removeMovie(id);
      if (getMovies().length < before) n += 1;
    }
    if (n) {
      activityLog.info('library', `Bulk removed ${n} movie(s)`);
      emitMoviesChanged();
    }
    return { removed: n };
  });

  ipcMain.handle('movies:update', (_e, tmdbId: number, partial: Partial<Movie>) => {
    const movies = getMovies();
    const idx = movies.findIndex((m) => m.tmdbId === tmdbId);
    if (idx < 0) throw new Error('Movie not found');
    movies[idx] = { ...movies[idx], ...partial, tmdbId };
    upsertMovie(movies[idx]);
    if ('monitored' in partial) {
      activityLog.info(
        'monitor',
        `${partial.monitored === false ? 'Paused' : 'Resumed'} monitoring: ${movies[idx].title}`,
        { tmdbId }
      );
    } else {
      activityLog.info('library', `Updated movie: ${movies[idx].title}`, {
        keys: Object.keys(partial || {}).join(','),
      });
    }
    emitMoviesChanged();
    return withMovieLocalStatus(movies[idx]);
  });

  ipcMain.handle('movies:refresh', async (_e, tmdbId: number) => {
    const settings = getSettings();
    const existing = getMovies().find((m) => m.tmdbId === tmdbId);
    if (!existing) throw new Error('Movie not found');
    activityLog.info('library', `Refresh movie: ${existing.title}`, { tmdbId });
    const movie = await fetchMovieDetail(
      tmdbId,
      settings.movieLibraryRoot,
      existing,
      downloadingMovieIds(),
      movieRoots(settings)
    );
    upsertMovie(movie);
    emitMoviesChanged();
    if (settings.autoDownload) {
      void autoDownloadMovie(movie, undefined, { allowUpgrade: true }).catch(() => undefined);
    }
    return movie;
  });

  ipcMain.handle('search:movie', async (_e, tmdbId: number) => {
    const settings = getSettings();
    const movie = getMovies().find((m) => m.tmdbId === tmdbId);
    if (!movie) throw new Error('Movie not found');
    const preferred = (movie.preferredResolution ||
      settings.defaultMovieResolution ||
      settings.defaultResolution) as Resolution;
    const sources = enabledTorrentSourceIds(settings);
    activityLog.info('search', `Movie search start: ${movie.title}`, {
      preferred,
      sources: sources.join(',') || '(none)',
    });
    const res = await searchMovieTorrents(
      settings,
      movie.title,
      movie.releaseYear,
      preferred,
      { imdbId: movie.imdbId, releaseDate: movie.releaseDate }
    );
    activityLog.info(
      'search',
      `Movie search done: ${movie.title} — ${res.results?.length || 0} result(s)`,
      {
        sourcesHit: sourcesInResults(res.results),
        error: res.error || '',
        yearFiltered: res.yearFiltered || 0,
        titleFiltered: res.titleFiltered || 0,
        blockFiltered: res.blockFiltered || 0,
      }
    );
    if (res.blockFiltered && res.blockFiltered > 0) {
      activityLog.info(
        'search',
        `Dropped ${res.blockFiltered} movie torrent(s) matching the block list for ${movie.title}`
      );
    }
    if (res.yearFiltered && res.yearFiltered > 0) {
      activityLog.info(
        'search',
        `Dropped ${res.yearFiltered} torrent(s) that are not ${movie.releaseYear}: ${movie.title}`
      );
    }
    if (res.titleFiltered && res.titleFiltered > 0) {
      activityLog.info(
        'search',
        `Dropped ${res.titleFiltered} torrent(s) that are not "${movie.title}" or not its release date`
      );
    }
    if (res.error && !res.results.length) {
      activityLog.warn('search', res.error);
    }
    return res;
  });

  ipcMain.handle(
    'download:startMovie',
    async (
      _e,
      payload: {
        tmdbId: number;
        magnet: string;
        candidates?: TorrentCandidate[];
        ignoreMinSize?: boolean;
      }
    ) => startPickedMovie(payload)
  );

  ipcMain.handle('download:bestMovie', async (_e, tmdbId: number) => {
    assertVpnAllowsTorrents();
    const settings = getSettings();
    const movie = getMovies().find((m) => m.tmdbId === tmdbId);
    if (!movie) throw new Error('Movie not found');
    const mRoots = movieRoots(settings);
    if (!mRoots.length) throw new Error('Set a movie library folder in Settings');
    const preferred = (movie.preferredResolution ||
      settings.defaultMovieResolution ||
      settings.defaultResolution) as Resolution;
    const res = await searchMovieTorrents(
      settings,
      movie.title,
      movie.releaseYear,
      preferred,
      { imdbId: movie.imdbId, releaseDate: movie.releaseDate }
    );
    const rules = qualityRules('movie', preferred);
    const triedList = loadTriedForMovie(tmdbId);
    const pool = filterResultsSkippingTried(res.results || [], triedList);
    const triedSkipped = (res.results?.length || 0) - pool.length;
    const best = pickAutoDownload(pool, preferred, 'movie', rules);
    if (!best?.magnet) {
      const summary = summarizeAutoRejects(pool, preferred, 'movie', rules, { triedSkipped });
      throw new Error(res.error && !(res.results?.length) ? res.error : `No matching torrent found (${summary})`);
    }
    const candidates = toHealthyPreferredCandidates(pool, preferred, 'movie');
    return startPickedMovie({
      tmdbId,
      magnet: best.magnet,
      candidates,
    });
  });

  ipcMain.handle('backup:export', async () => {
    const data = exportBackupData();
    const { canceled, filePath } = await dialog.showSaveDialog({
      title: 'Export Nightfeed backup',
      defaultPath: `nightfeed-backup-${new Date().toISOString().slice(0, 10)}.json`,
      filters: [{ name: 'JSON backup', extensions: ['json'] }],
    });
    if (canceled || !filePath) return { ok: false, canceled: true };
    fileTransferInFlight += 1;
    try {
    await writeBackupJsonViaPool(filePath, data);
    activityLog.info('backup', 'Exported backup', { path: filePath });
    return { ok: true, path: filePath };
    } finally {
      fileTransferInFlight = Math.max(0, fileTransferInFlight - 1);
    }
  });

  ipcMain.handle('backup:import', async () => {
    const { canceled, filePaths } = await dialog.showOpenDialog({
      title: 'Import Nightfeed backup',
      filters: [{ name: 'JSON backup', extensions: ['json'] }],
      properties: ['openFile'],
    });
    if (canceled || !filePaths?.[0]) return { ok: false, canceled: true };
    fileTransferInFlight += 1;
    try {
    let parsed: unknown;
    try {
      parsed = await readBackupJsonViaPool(filePaths[0]);
    } catch {
      throw new Error('Backup file is not valid JSON');
    }
    const counts = importBackupData(parsed);
    const settings = getSettings();
    downloadEngine.applySettings({
      maxConnections: settings.maxConnections,
      maxDownloadSpeedKBps: settings.maxDownloadSpeedKBps,
      maxUploadSpeedKBps: settings.maxUploadSpeedKBps,
      bindAddress: vpnManager.getBindAddress(),
    bindIfIndex: vpnManager.getBindIfIndex(),
      vpnHold: torrentVpnHold(),
      processFolder: settings.processFolder || '',
    });
    applyLoginItem(!!settings.launchOnStartup);
    applyCrashRestartTask(!!settings.restartOnCrash);
    telegramBot.sync(settings);
    const portalSettings = ensureWebPortalSecrets(settings);
    webPortal.sync(portalSettings);
    liveTv.sync(settings);
    const mcpSettings = ensureMcpSecret(settings);
    nightfeedMcp.sync(mcpSettings);
    configureUpdaterFeed();
    scheduleRefresh();
    if (mainWindow && !mainWindow.isDestroyed()) {
      mainWindow.webContents.send('settings:changed', getSettings());
    }
    emitLibraryChanged();
    emitMoviesChanged();
    emitRequestsChanged();
    pushDownloads({ persist: 'skip' });
    activityLog.info('backup', 'Imported backup', {
      path: filePaths[0],
      ...Object.fromEntries(
        Object.entries(counts || {}).map(([k, v]) => [k, v])
      ),
    });
    return { ok: true, ...counts, path: filePaths[0] };
    } finally {
      fileTransferInFlight = Math.max(0, fileTransferInFlight - 1);
    }
  });

    ipcMain.handle('telegram:status', () => telegramBot.getStatus(getSettings()));
  ipcMain.handle('telegram:test', async () => {
    activityLog.info('telegram', 'Sending test message');
    const r = await telegramBot.sendTest(getSettings());
    if (r?.ok) activityLog.info('telegram', 'Test message sent');
    else activityLog.warn('telegram', `Test message failed: ${r?.error || 'unknown'}`);
    return r;
  });
  ipcMain.handle('requests:list', async () => {
    const all = getTelegramRequests();
    return enrichTelegramRequests(all);
  });
  ipcMain.handle('requests:pendingCount', () => {
    return getTelegramRequests().filter((r) => r.status === 'pending').length;
  });
  ipcMain.handle(
    'requests:resolve',
    async (_e, id: string, action: 'approved' | 'denied') => {
      if (action !== 'approved' && action !== 'denied') {
        return { ok: false, message: 'Invalid action' };
      }
      const result = await resolveTelegramRequest(String(id || ''), action, 0);
      return result;
    }
  );
  ipcMain.handle('liveTv:status', () => liveTv.getStatus(getSettings()));
  ipcMain.handle('liveTv:channels', () => withLogoPreviews(getLiveTvLineup()));
  ipcMain.handle('liveTv:refresh', async () => {
    activityLog.info('livetv', 'Refreshing Live TV sources');
    const r = await liveTv.refreshSources();
    activityLog.info('livetv', 'Live TV sources refreshed');
    return withLogoPreviews(r);
  });
  ipcMain.handle('liveTv:setChannels', (_e, channels: LiveTvChannel[]) => {
    if (!Array.isArray(channels)) return withLogoPreviews(getLiveTvLineup());
    activityLog.info('livetv', `Saving Live TV lineup (${channels.length} channel(s))`);
    setLiveTvLineup(
      channels.map((c, i) => ({
        id: String(c.id || ''),
        name: String(c.name || `Channel ${i + 1}`),
        number: Math.max(1, Math.floor(Number(c.number) || i + 1)),
        group: String(c.group || ''),
        logo: String(c.logo || ''),
        tvgId: String(c.tvgId || ''),
        url: String(c.url || ''),
        enabled: !!c.enabled,
        logoCustom: !!c.logoCustom,
        epgCustom: !!c.epgCustom,
        fakeEpg: !!c.fakeEpg,
        kind: c.kind === 'library' ? 'library' : 'iptv',
        libraryMode: c.libraryMode,
        showTmdbId: c.showTmdbId != null ? Number(c.showTmdbId) : null,
      }))
    );
    liveTv.probeLibraryDurationsInBackground();
    return withLogoPreviews(getLiveTvLineup());
  });
  ipcMain.handle('liveTv:epgOptions', () => liveTv.epgOptions());
  ipcMain.handle('liveTv:setIcon', (_e, channelId: string, filePath: string) => {
    return liveTv.applyChannelIcon(String(channelId || ''), String(filePath || ''));
  });
  ipcMain.handle('liveTv:testChannel', (_e, channelId: string) => {
    return liveTv.testChannel(String(channelId || ''));
  });
  ipcMain.handle('liveTv:clearError', () => {
    return liveTv.clearError(getSettings());
  });
  ipcMain.handle('dialog:pickFile', async (_e, filters?: Array<{ name: string; extensions: string[] }>) => {
    const r = await dialog.showOpenDialog(mainWindow!, {
      properties: ['openFile'],
      filters: filters?.length ? filters : [{ name: 'M3U', extensions: ['m3u', 'm3u8', 'txt'] }],
    });
    return r.canceled ? null : r.filePaths[0] || null;
  });

  ipcMain.handle('webPortal:status', () => {
    const s = getSettings();
    const st = webPortal.getStatus(s);
    st.urls = st.listening ? portalPublicUrls(s, pickLanIpv4()) : [];
    return st;
  });

  ipcMain.handle('app:isReady', () => uiBackendReady);
  ipcMain.handle('app:getVersion', () => app.getVersion());
  ipcMain.handle('app:getThreadInfo', () => {
    const search = getSearchPoolInfo();
    const torrent = getTorrentEngineInfo();
    const meta = getMetadataPoolInfo();
    const library = getLibraryPoolInfo();
    const hunt = getHuntPoolInfo();
    return {
      searchWorkers: search.size,
      searchUsingWorkers: search.usingWorkers,
      metadataWorker: meta.usingWorker,
      libraryWorker: library.usingWorker,
      huntWorker: hunt.usingWorker,
      cpus: search.cpus,
      torrentMode: torrent.mode,
      torrentDetail: torrent.detail,
    };
  });
  ipcMain.handle('update:status', () => ({ ...updateState }));
  ipcMain.handle('update:check', async () => checkForUpdates(true));
  ipcMain.handle('update:download', async () => downloadAppUpdate());
  ipcMain.handle('update:install', async () => {
    if (!updateState.downloaded) return;
    activityLog.info('updater', `Installing update v${updateState.version || '?'}`);
    try {
      downloadEngine.destroy();
    } catch {
      // ignore
    }
    try {
      await vpnManager.disconnect();
    } catch {
      // ignore
    }
    autoUpdater.quitAndInstall(false, true);
  });

  ipcMain.handle('log:get', (_e, opts?: { maxBytes?: number }) => {
    const maxBytes = opts?.maxBytes;
    return activityLog.readAll(typeof maxBytes === 'number' ? maxBytes : undefined);
  });
  ipcMain.handle('log:tail', (_e, opts?: { lines?: number }) => {
    const lines = opts?.lines;
    return activityLog.tail(typeof lines === 'number' ? lines : 800);
  });
  ipcMain.handle('log:openFolder', async () => activityLog.openFolder());
  ipcMain.handle('log:path', () => ({
    dir: activityLog.getDir(),
    file: activityLog.getCurrentPath(),
  }));

  ipcMain.handle('poster:cache', async (_e, url: string) => {
    try {
      return await ensurePosterCached(String(url || ''));
    } catch {
      return url;
    }
  });

  ipcMain.handle('vpn:status', async () => {
    await vpnManager.refreshDetect();
    return vpnManager.getStatus(getSettings());
  });

  ipcMain.handle('vpn:detect', async () => {
    await vpnManager.refreshDetect();
    pushVpnStatus();
    return vpnManager.getStatus(getSettings());
  });

  ipcMain.handle('vpn:importConfig', async () => {
    const res = await dialog.showOpenDialog(mainWindow!, {
      title: 'Import OpenVPN configuration',
      properties: ['openFile'],
      filters: [
        { name: 'OpenVPN config', extensions: ['ovpn', 'conf'] },
        { name: 'All files', extensions: ['*'] },
      ],
    });
    if (res.canceled || !res.filePaths[0]) return { canceled: true };
    const imported = await vpnManager.importConfig(res.filePaths[0]);
    activityLog.info('vpn', `Imported OpenVPN config: ${imported.configName || 'config'}`, {
      // path only — never credentials
      path: imported.configPath || '',
    });
    const next = setSettings({
      vpnConfigPath: imported.configPath,
      vpnConfigName: imported.configName,
      vpnEnabled: true,
    });
    pushVpnStatus(next);
    return { ok: true, ...imported, settings: next };
  });

  ipcMain.handle('vpn:connect', async () => {
    const s = getSettings();
    if (!s.vpnConfigPath) {
      throw new Error('Import an .ovpn file first');
    }
    activityLog.info('vpn', 'Connect requested');
    // password never logged
    await vpnManager.connect({
      configPath: s.vpnConfigPath,
      username: s.vpnUsername || '',
      password: s.vpnPassword || '',
    });
    applyTorrentBindFromVpn();
    pushVpnStatus();
    return vpnManager.getStatus(getSettings());
  });

  ipcMain.handle('vpn:disconnect', async () => {
    activityLog.info('vpn', 'Disconnect requested');
    await vpnManager.disconnect();
    applyTorrentBindFromVpn();
    pushVpnStatus();
    return vpnManager.getStatus(getSettings());
  });

  ipcMain.handle('mcp:status', () => nightfeedMcp.status(getSettings()));
  nightfeedMcp.setApi(buildMcpApi());
}

function slimTorrents(results: Array<{ title?: string; resolution?: string | null; size?: number; seeders?: number; infoHash?: string; magnet?: string }> | undefined) {
  return (results || []).slice(0, 20).map((item) => ({
    title: item.title || '',
    resolution: item.resolution || '',
    size: item.size || 0,
    seeders: item.seeders || 0,
    infoHash: item.infoHash || '',
    magnet: item.magnet || '',
  }));
}

function buildMcpApi() {
  return {
    version: app.getVersion(),
    status: () => {
      const shows = getShows();
      const movies = getMovies();
      const downloads = downloadEngine.list();
      const requests = getTelegramRequests().filter((item) => item.status === 'pending');
      return {
        version: app.getVersion(),
        shows: shows.length,
        movies: movies.length,
        downloads: downloads.filter((item) => item.status === 'downloading' || item.status === 'queued').length,
        pendingRequests: requests.length,
      };
    },
    listShows: () => getShows().slice(0, 300).map((show) => ({
      mazeId: show.tmdbId,
      name: show.name,
      status: show.status,
      premiered: show.firstAirDate,
      preferredResolution: show.preferredResolution || '',
    })),
    getShow: (mazeId: number) => {
      const show = getShows().find((item) => item.tmdbId === mazeId);
      if (!show) throw new Error('Show not found');
      return {
        mazeId: show.tmdbId,
        name: show.name,
        status: show.status,
        overview: (show.overview || '').slice(0, 600),
        premiered: show.firstAirDate,
        preferredResolution: show.preferredResolution || '',
        seasons: (show.seasons || []).map((season) => ({
          season: season.seasonNumber,
          episodes: (season.episodes || []).map((episode) => ({
            episode: episode.episodeNumber,
            name: episode.name,
            airDate: episode.airDate,
            status: episode.status,
          })),
        })),
      };
    },
    searchShows: async (query: string) => {
      const rows = await searchShowsMeta(query);
      return (rows || []).slice(0, 12).map((item) => ({
        mazeId: item.id,
        name: item.name,
        premiered: item.firstAirDate || '',
      }));
    },
    addShow: (mazeId: number, policy: 'all' | 'future' | 'manual') => addShowWithPolicy(mazeId, policy),
    removeShow: async (mazeId: number) => {
      const show = getShows().find((item) => item.tmdbId === mazeId);
      removeShow(mazeId);
      emitLibraryChanged();
      return { removed: show?.name || String(mazeId) };
    },
    setEpisodeStatus: async (mazeId: number, season: number, episode: number, status: 'missing' | 'downloaded' | 'ignored' | 'upcoming') => {
      const show = getShows().find((item) => item.tmdbId === mazeId);
      if (!show) throw new Error('Show not found');
      setEpisodeOverride(mazeId, season, episode, status);
      if (status === 'ignored') cancelActiveDownloadsForEpisode(mazeId, season, episode, 'ignored by agent');
      emitLibraryChanged();
      return { mazeId, season, episode, status };
    },
    searchEpisodeTorrents: async (mazeId: number, season: number, episode: number) => {
      const settings = getSettings();
      const show = getShows().find((item) => item.tmdbId === mazeId);
      if (!show) throw new Error('Show not found');
      const preferred = (show.preferredResolution || settings.defaultResolution) as Resolution;
      let airDate: string | null | undefined;
      for (const seasonObj of show.seasons || []) {
        const found = (seasonObj.episodes || []).find((item) => item.seasonNumber === season && item.episodeNumber === episode);
        if (found) airDate = found.airDate;
      }
      const res = await searchEpisodeTorrents(settings, show.name, season, episode, preferred, {
        imdbId: show.imdbId,
        mazeId: show.tmdbId,
        airDate,
      });
      return { query: res.query, error: res.error || '', results: slimTorrents(res.results) };
    },
    downloadEpisode: async (input: { mazeId: number; season: number; episode: number; magnet?: string; ignoreMinSize?: boolean }) => {
      let magnet = input.magnet || '';
      let candidates: TorrentCandidate[] | undefined;
      const show = getShows().find((item) => item.tmdbId === input.mazeId);
      if (!show) throw new Error('Show not found');
      if (!magnet) {
        const settings = getSettings();
        const preferred = (show.preferredResolution || settings.defaultResolution) as Resolution;
        const res = await searchEpisodeTorrents(settings, show.name, input.season, input.episode, preferred, {
          imdbId: show.imdbId,
          mazeId: show.tmdbId,
        });
        const rules = qualityRulesForPick(qualityRules('episode', preferred, show), input.ignoreMinSize);
        const triedList = loadTriedForEpisode(input.mazeId, input.season, input.episode);
        const pool = filterResultsSkippingTried(res.results || [], triedList);
        const triedSkipped = (res.results?.length || 0) - pool.length;
        const best = pickAutoDownload(pool, preferred, 'episode', rules);
        if (!best?.magnet) {
          const summary = summarizeAutoRejects(pool, preferred, 'episode', rules, { triedSkipped });
          throw new Error(res.error && !(res.results?.length) ? res.error : `No matching torrent found (${summary})`);
        }
        magnet = best.magnet;
        candidates = toCandidates(filterQualityResults(pool, preferred, 'episode', rules));
      }
      let episodeTitle = '';
      for (const seasonObj of show?.seasons || []) {
        const found = (seasonObj.episodes || []).find((item) => item.seasonNumber === input.season && item.episodeNumber === input.episode);
        if (found) episodeTitle = found.name;
      }
      const item = await startPickedEpisode({
        tmdbId: input.mazeId,
        season: input.season,
        episode: input.episode,
        episodeTitle,
        magnet,
        candidates,
        ignoreMinSize: input.ignoreMinSize,
      });
      return { id: item.id, name: item.name, status: item.status };
    },
    listMovies: () => getMovies().slice(0, 300).map((movie) => ({
      id: movie.tmdbId,
      title: movie.title,
      year: movie.releaseYear || null,
      status: movie.status,
      preferredResolution: movie.preferredResolution || '',
    })),
    getMovie: (id: number) => {
      const movie = getMovies().find((item) => item.tmdbId === id);
      if (!movie) throw new Error('Movie not found');
      return {
        id: movie.tmdbId,
        title: movie.title,
        year: movie.releaseYear || null,
        status: movie.status,
        overview: (movie.overview || '').slice(0, 600),
        runtime: movie.runtime || null,
        preferredResolution: movie.preferredResolution || '',
        monitored: movie.monitored !== false,
      };
    },
    searchMovies: async (query: string) => {
      const rows = await searchMoviesMeta(query);
      return (rows || []).slice(0, 12).map((item) => ({
        id: item.id,
        title: item.title,
        year: item.releaseYear || null,
      }));
    },
    addMovie: async (id: number) => {
      const movie = await addMovieById(id);
      return { id: movie.tmdbId, title: movie.title, year: movie.releaseYear || null };
    },
    removeMovie: async (id: number) => {
      const movie = getMovies().find((item) => item.tmdbId === id);
      removeMovie(id);
      emitMoviesChanged();
      return { removed: movie?.title || String(id) };
    },
    searchMovieTorrents: async (id: number) => {
      const settings = getSettings();
      const movie = getMovies().find((item) => item.tmdbId === id);
      if (!movie) throw new Error('Movie not found');
      const preferred = (movie.preferredResolution || settings.defaultMovieResolution || settings.defaultResolution) as Resolution;
      const res = await searchMovieTorrents(settings, movie.title, movie.releaseYear, preferred, {
        imdbId: movie.imdbId,
        releaseDate: movie.releaseDate,
      });
      return { query: res.query, error: res.error || '', results: slimTorrents(res.results) };
    },
    downloadMovie: async (input: { id: number; magnet?: string; ignoreMinSize?: boolean }) => {
      let magnet = input.magnet || '';
      let candidates: TorrentCandidate[] | undefined;
      if (!magnet) {
        const settings = getSettings();
        const movie = getMovies().find((item) => item.tmdbId === input.id);
        if (!movie) throw new Error('Movie not found');
        const preferred = (movie.preferredResolution || settings.defaultMovieResolution || settings.defaultResolution) as Resolution;
        const res = await searchMovieTorrents(settings, movie.title, movie.releaseYear, preferred, {
          imdbId: movie.imdbId,
          releaseDate: movie.releaseDate,
        });
        const rules = qualityRulesForPick(qualityRules('movie', preferred), input.ignoreMinSize);
        const triedList = loadTriedForMovie(input.id);
        const pool = filterResultsSkippingTried(res.results || [], triedList);
        const triedSkipped = (res.results?.length || 0) - pool.length;
        const best = pickAutoDownload(pool, preferred, 'movie', rules);
        if (!best?.magnet) {
          const summary = summarizeAutoRejects(pool, preferred, 'movie', rules, { triedSkipped });
          throw new Error(res.error && !(res.results?.length) ? res.error : `No matching torrent found (${summary})`);
        }
        magnet = best.magnet;
        candidates = toCandidates(filterQualityResults(pool, preferred, 'movie', rules));
      }
      const item = await startPickedMovie({
        tmdbId: input.id,
        magnet,
        candidates,
        ignoreMinSize: input.ignoreMinSize,
      });
      return { id: item.id, name: item.name, status: item.status };
    },
    listDownloads: () => downloadEngine.list().map((item) => ({
      id: item.id,
      name: item.name,
      status: item.status,
      progress: item.progress,
      downloadSpeed: item.downloadSpeed,
      kind: item.kind || 'episode',
    })),
    pauseDownload: (id: string) => {
      downloadEngine.pause(id);
      pushDownloads({ persist: 'now' });
      return { id, status: 'paused' };
    },
    resumeDownload: (id: string) => {
      assertVpnAllowsTorrents();
      downloadEngine.resume(id);
      pushDownloads({ persist: 'now' });
      return { id, status: 'resumed' };
    },
    cancelDownload: (id: string) => {
      const item = downloadEngine.list().find((entry) => entry.id === id);
      if (item) rememberTriedFromItem(item);
      downloadEngine.cancel(id);
      pushDownloads({ persist: 'now' });
      return { id, status: 'cancelled' };
    },
    listRequests: () => getTelegramRequests().slice(0, 40).map((item) => ({
      id: item.id,
      title: item.title,
      mediaType: item.mediaType,
      status: item.status,
      year: item.year || null,
    })),
    resolveRequest: (id: string, action: 'approved' | 'denied') => resolveTelegramRequest(id, action, 0),
    refreshShow: async (mazeId: number) => {
      const show = getShows().find((item) => item.tmdbId === mazeId);
      if (!show) throw new Error('Show not found');
      const updated = await refreshOne(show);
      await autoDownloadForShows([updated]);
      emitLibraryChanged();
      return { mazeId, name: updated.name };
    },
    refreshMovie: async (id: number) => {
      const settings = getSettings();
      const existing = getMovies().find((item) => item.tmdbId === id);
      if (!existing) throw new Error('Movie not found');
      const movie = await fetchMovieDetail(
        id,
        settings.movieLibraryRoot,
        existing,
        downloadingMovieIds(),
        movieRoots(settings)
      );
      upsertMovie(movie);
      emitMoviesChanged();
      return { id: movie.tmdbId, title: movie.title, status: movie.status };
    },
  };
}

app.whenReady().then(async () => {
  if (!singleInstanceAllowed) return;
  if (isCrashWatchdogArg()) {
    runCrashWatchdog();
    app.exit(0);
    return;
  }
  try {
    protocol.handle('nfaddon', (request) => {
      let addonId = '';
      let pageId = '';
      try {
        const url = new URL(request.url);
        addonId = url.searchParams.get('addon') || '';
        pageId = url.searchParams.get('page') || '';
      } catch {
        return new Response('Bad addon page', { status: 400 });
      }
      const html = addonHost.renderAddonPage(addonId, pageId);
      if (!html) return new Response('Addon page not found', { status: 404, headers: { 'Content-Type': 'text/plain' } });
      return new Response(html, {
        headers: {
          'Content-Type': 'text/html; charset=utf-8',
          'Content-Security-Policy': "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src http: https: data:;",
        },
      });
    });
    protocol.handle('nfimg', async (request) => {
      const file = resolveNfimgFile(request.url);
      if (!file || !fs.existsSync(file)) {
        return new Response('Not found', { status: 404 });
      }
      return net.fetch(pathToFileURL(file).toString());
    });
  } catch (err) {
    console.error('[poster-cache] protocol', err);
  }
  try {
    Menu.setApplicationMenu(null);
  } catch {
    // ignore
  }
  activityLog.init();
  activityLog.info('app', `Nightfeed starting v${app.getVersion()}`);
  activityLog.on('changed', () => {
    mainWindow?.webContents.send('log:changed');
  });
  registerIpc();
  addonHost.startAddons({
    userData: app.getPath('userData'),
    version: app.getVersion(),
    getShows: () => getShows(),
    getMovies: () => getMovies(),
    addShow: (mazeId, policy) => addShowWithPolicy(mazeId, policy || 'manual'),
    addMovie: async (imdbNumericId) => {
      const settings = getSettings();
      if (!movieRoots(settings).length) {
        throw new Error('Set a movie library folder in Settings before adding movies');
      }
      const existing = getMovies().find((m) => m.tmdbId === imdbNumericId);
      const movie = await fetchMovieDetail(
        imdbNumericId,
        settings.movieLibraryRoot,
        existing,
        downloadingMovieIds(),
        movieRoots(settings)
      );
      upsertMovie(movie);
      emitMoviesChanged();
      return movie;
    },
    removeShow: async (mazeId) => {
      removeShow(mazeId);
      emitLibraryChanged(true);
    },
    removeMovie: async (imdbNumericId) => {
      removeMovie(imdbNumericId);
      emitMoviesChanged();
    },
    listDownloads: () => downloadEngine.list(),
    notify: (message) => notify(message),
    log: (level, message) => activityLog[level]('addon', message),
    broadcast: (channel, payload) => mainWindow?.webContents.send(channel, payload),
    submitMusicRequest: async (input) => {
      const title = String(input?.title || '').trim();
      if (!title) return { ok: false, message: 'Say which song or playlist to request.' };
      return submitPendingMediaRequest({
        mediaType: 'music',
        mediaId: musicRequestKey(title),
        title,
        year: input?.year ?? null,
        overview: input?.overview,
        posterUrl: input?.posterUrl || null,
        requesterChatId: Number(input?.requesterChatId) || 0,
        requesterName: input?.requesterName,
        source: 'telegram',
      });
    },
    ensureFfmpeg: async () => (await ensureFfmpeg(getSettings().liveTvFfmpegPath)) || '',
    completeMusicRequest: (id) => {
      const req = getTelegramRequest(String(id || ''));
      if (!req || req.mediaType !== 'music') return { ok: false, message: 'Unknown request' };
      upsertTelegramRequest({
        ...req,
        status: 'downloaded',
        resolvedAt: req.resolvedAt || new Date().toISOString(),
      });
      emitRequestsChanged();
      if (req.requesterChatId) {
        void telegramBot.notifyChat(
          getSettings(),
          req.requesterChatId,
          `<b>Saved</b>\n${escapeHtml(req.title)}`,
          req.posterUrl
        ).catch(() => undefined);
      }
      return { ok: true, message: 'Marked downloaded' };
    },
    failMusicRequest: (id, message) => {
      const req = getTelegramRequest(String(id || ''));
      if (!req || req.mediaType !== 'music') return { ok: false, message: 'Unknown request' };
      const reason = String(message || 'Download failed').slice(0, 300);
      activityLog.warn('addon', `Music download failed: ${req.title} — ${reason}`);
      if (req.requesterChatId) {
        void telegramBot.notifyChat(
          getSettings(),
          req.requesterChatId,
          `<b>Could not download</b>\n${escapeHtml(req.title)}\n${escapeHtml(reason)}`,
          req.posterUrl
        ).catch(() => undefined);
      }
      return { ok: true, message: reason };
    },
  });
  const booted = ensureMcpSecret(getSettings());
  nightfeedMcp.sync(booted);
  createWindow();
  writeSessionLock();
  wireTelegram();
  setupAutoUpdater();
  await vpnManager.refreshDetect();
  vpnManager.on('status', () => {
    applyTorrentBindFromVpn();
    pushVpnStatus();
  });
  vpnManager.on('bind', () => {
    applyTorrentBindFromVpn();
    pushVpnStatus();
  });
  vpnManager.on('drop', (detail: string) => {
    applyTorrentBindFromVpn();
    pushVpnStatus();
    const s = getSettings();
    if (s.vpnRequireForTorrents) {
      alertVpnKillSwitch(typeof detail === 'string' && detail ? detail : 'OpenVPN connection dropped.');
    }
    if (s.vpnEnabled && s.vpnConfigPath && !vpnReconnectAttempt) {
      vpnReconnectAttempt = true;
      void startVpnFromSettings().finally(() => {
        vpnReconnectAttempt = false;
        applyTorrentBindFromVpn();
        pushVpnStatus();
      });
    }
  });
  await ensureTorrentEngine();
  // Wire progress listeners BEFORE restore so the first promotions are not dropped.
  const progressMilestones = new Map<string, number>();
  downloadEngine.on('update', () => {
    try {
      for (const d of downloadEngine.list()) {
        if (d.status !== 'downloading') continue;
        const pct = Math.floor((d.progress || 0) * 100);
        const prev = progressMilestones.get(d.id) || 0;
        let next = prev;
        for (const mark of [25, 50, 75]) {
          if (pct >= mark && prev < mark) next = mark;
        }
        if (next > prev) {
          progressMilestones.set(d.id, next);
          activityLog.info('download', `Progress ${next}%: ${d.name}`, {
            infoHash: shortInfoHash(d.infoHash || d.magnet) || d.infoHash || '',
          });
        }
      }
      for (const id of [...progressMilestones.keys()]) {
        if (!downloadEngine.list().some((d) => d.id === id && d.status === 'downloading')) {
          progressMilestones.delete(id);
        }
      }
    } catch {
      // ignore
    }
    pushDownloads({ persist: 'debounce' });
  });
  // Apply bind/VPN/processFolder before re-queuing persisted downloads.
  {
    const settings = getSettings();
    await downloadEngine.applySettingsAsync({
      maxConnections: settings.maxConnections,
      maxDownloadSpeedKBps: settings.maxDownloadSpeedKBps,
      maxUploadSpeedKBps: settings.maxUploadSpeedKBps,
      bindAddress: vpnManager.getBindAddress(),
      bindIfIndex: vpnManager.getBindIfIndex(),
      vpnHold: torrentVpnHold(),
      processFolder: settings.processFolder || '',
    });
  }
  await restorePersistedDownloads();
  downloadEngine.kickQueue();
  if (getTorrentEngineInfo().mode === 'in-process') {
    const fail = getLastUtilityFailure();
    const why = fail
      ? `path=${fail.pathTried}; exists=${fail.pathExists ? 'yes' : 'no'}` +
        (fail.forkError ? `; fork=${fail.forkError}` : '') +
        (fail.timedOut ? '; timedOut' : '') +
        (fail.exitCode != null ? `; exit=${fail.exitCode}` : '') +
        (fail.stderr ? `; stderr=${String(fail.stderr).slice(0, 240)}` : '') +
        (fail.note ? `; ${fail.note}` : '')
      : getTorrentEngineInfo().detail;
    activityLog.warn('download', `Download worker unavailable; using UI process until restart. ${why}`);
    notify(
      'Download worker unavailable — using UI process until restart. See log for details.',
      'warn'
    );
  } else {
    activityLog.info('download', 'Download engine: utilityProcess (one worker + floater on failure)');
  }

  downloadEngine.on('fallback-in-process', (reason: string) => {
    const fail = getLastUtilityFailure();
    const extra = fail
      ? `path=${fail.pathTried}; exit=${fail.exitCode ?? ''}; ${fail.stderr ? String(fail.stderr).slice(0, 160) : fail.note || ''}`
      : reason || '';
    activityLog.warn('download', `Switched to UI process mid-session: ${reason || 'unknown'}${extra ? ` | ${extra}` : ''}`);
    notify(
      'Download worker unavailable — using UI process until restart. See log for details.',
      'warn'
    );
  });
  downloadEngine.on('reject-exe', (item: DownloadItem) => {
    activityLog.warn('download', `Cancel/abandon: ${item?.name || 'download'}`, {
      reason: cancelReasonFromError(item?.error),
      infoHash: shortInfoHash(item?.infoHash || item?.magnet) || item?.infoHash || '',
      error: item?.error || '',
    });
    void tryNextAfterExeReject(item);
  });
  downloadEngine.on('engine-error', (msg: string) => {
    activityLog.error('download', `Engine error: ${msg || 'unknown'}`);
  });
  downloadEngine.on('done', (item: DownloadItem & { downloadedResolution?: Resolution }) => {
    if (item?.kind === 'movie' && item.movieId != null) {
      const movie = getMovies().find((m) => m.tmdbId === item.movieId);
      if (movie) {
        movie.status = 'downloaded';
        movie.localPath = item.savePath || movie.localPath;
        if (item.downloadedResolution) movie.downloadedResolution = item.downloadedResolution;
        else if (item.savePath) {
          movie.downloadedResolution =
            detectResolution(path.basename(item.savePath)) || movie.downloadedResolution;
        }
        upsertMovie(withMovieLocalStatus(movie));
      }
      emitMoviesChanged();
    } else if (item?.showId != null && item.seasonNumber != null && item.episodeNumber != null) {
      const alreadyIgnored =
        getEpisodeOverride(item.showId, item.seasonNumber, item.episodeNumber) === 'ignored';
      if (alreadyIgnored) {
        activityLog.info(
          'download',
          `Complete but kept Ignored: ${item.showName || item.name} S${pad2(item.seasonNumber)}E${pad2(item.episodeNumber)}`,
          {
            infoHash: shortInfoHash(item.infoHash || item.magnet) || item.infoHash || '',
            reason: 'ignored override',
          }
        );
      } else {
        setEpisodeOverride(item.showId, item.seasonNumber, item.episodeNumber, 'downloaded');
      }
      const res =
        item.downloadedResolution ||
        (item.savePath ? detectResolution(path.basename(item.savePath)) : null);
      if (res) setEpisodeResolution(item.showId, item.seasonNumber, item.episodeNumber, res);
      const show = getShows().find((s) => s.tmdbId === item.showId);
      if (show) {
        upsertShow(withLocalStatuses(show));
      }
      emitLibraryChanged();
    }
    if (item?.sourceTorrentPath && /\.torrent$/i.test(item.sourceTorrentPath)) {
      try {
        fs.unlinkSync(item.sourceTorrentPath);
        activityLog.info('download', `Removed torrent file: ${item.sourceTorrentPath}`);
      } catch {
        // The video is already in the library. A locked torrent file can stay.
      }
    }
    if (item?.name) {
      activityLog.info('download', `Complete: ${item.name}`, {
        infoHash: shortInfoHash(item.infoHash || item.magnet) || item.infoHash || '',
        kind: item.kind || '',
      });
      notify(`Finished: ${item.name}`, 'ok');
    }
    {
      const nfoPaths = (item as DownloadItem & { nfoWritten?: string[] })?.nfoWritten;
      const label =
        item?.kind === 'movie'
          ? item.showName || item.name || 'movie'
          : item
            ? `${item.showName} S${pad2(item.seasonNumber)}E${pad2(item.episodeNumber)}`
            : 'download';
      logNfoWritten(nfoPaths, label);
    }
    {
      const poster =
        item?.kind === 'movie'
          ? getMovies().find((m) => m.tmdbId === item.movieId)?.posterPath
          : getShows().find((s) => s.tmdbId === item?.showId)?.posterPath;
      const title =
        item?.kind === 'movie'
          ? item.showName || item.name
          : item
            ? `${item.showName} S${pad2(item.seasonNumber)}E${pad2(item.episodeNumber)}${
                item.episodeTitle ? ` — ${item.episodeTitle}` : ''
              }`
            : '';
      if (title) {
        appendDownloadHistory({
          at: new Date().toISOString(),
          title,
          kind: item.kind === 'movie' ? 'movie' : 'episode',
          posterUrl: poster || null,
        });
      }
    }
    if (item?.telegramRequestId) {
      const linked = getTelegramRequest(item.telegramRequestId);
      if (linked && (linked.status === 'approved' || linked.status === 'pending')) {
        upsertTelegramRequest({
          ...linked,
          status: 'downloaded',
          resolvedAt: linked.resolvedAt || new Date().toISOString(),
        });
        emitRequestsChanged();
      }
    }
    if (item?.notifyChatId) {
      const title =
        item.kind === 'movie'
          ? item.showName || item.name
          : `${item.showName} S${pad2(item.seasonNumber)}E${pad2(item.episodeNumber)}${
              item.episodeTitle ? ` — ${item.episodeTitle}` : ''
            }`;
      const poster =
        item.kind === 'movie'
          ? getMovies().find((m) => m.tmdbId === item.movieId)?.posterPath
          : getShows().find((s) => s.tmdbId === item.showId)?.posterPath;
      void telegramBot
        .notifyChat(
          getSettings(),
          item.notifyChatId,
          `<b>Download finished</b>\n${escapeHtml(title)}`,
          poster
        )
        .catch(() => undefined);
    }
    pushDownloads({ persist: 'now' });
    void maybeFtpUpload(item?.savePath, item?.name || path.basename(item?.savePath || 'file'));
  });
  const settings = getSettings();
  await downloadEngine.applySettingsAsync({
    maxConnections: settings.maxConnections,
    maxDownloadSpeedKBps: settings.maxDownloadSpeedKBps,
    maxUploadSpeedKBps: settings.maxUploadSpeedKBps,
    bindAddress: vpnManager.getBindAddress(),
    bindIfIndex: vpnManager.getBindIfIndex(),
    vpnHold: torrentVpnHold(),
    processFolder: settings.processFolder || '',
  });
  downloadEngine.kickQueue();
  applyLoginItem(!!settings.launchOnStartup);
  applyCrashRestartTask(!!settings.restartOnCrash);
  scheduleRefresh();
  startMemorySoftReboot({
    isBusy: memoryRestartBusy,
    log: (message) => activityLog.info('app', message),
    notify: (message) => notify(message, 'info'),
  });
  void autoConnectVpnOnLaunch();
  signalUiReady();
  activityLog.info('app', 'UI ready');

  // Non-blocking update check on startup (after network interfaces settle), then every 6 hours
  setTimeout(() => {
    void checkForUpdates(false);
  }, 15000);
  setInterval(() => {
    void checkForUpdates(false);
  }, 6 * 60 * 60 * 1000);
  setTimeout(() => {
    void maybeSendDailyBriefing();
  }, 20000);
  setInterval(() => {
    void maybeSendDailyBriefing();
  }, 15 * 60 * 1000);

  app.on('activate', () => {
    if (BrowserWindow.getAllWindows().length === 0) createWindow();
  });
});

app.on('before-quit', () => {
  isQuitting = true;
  flushDownloadsSyncOnQuit();
  activityLog.info('app', 'Nightfeed quitting');
  activityLog.destroy();
  clearSessionLock();
});

app.on('window-all-closed', () => {
  if (process.platform !== 'darwin') {
    flushDownloadsSyncOnQuit();
    clearSessionLock();
    telegramBot.stop();
    webPortal.stop();
    void nightfeedMcp.stop();
    liveTv.stop();
    void vpnManager.disconnect();
    downloadEngine.destroy();
    void destroySearchPool();
    void destroyMetadataPool();
    void destroyLibraryPool();
    void destroyHuntPool();
    void destroyBackupPool();
    void destroyFtpPool();
    void destroyLiveTvPool();
    void destroyTelegramSendPool();
    app.quit();
  }
});
