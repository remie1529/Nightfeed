import { EventEmitter } from 'events';
import fs from 'fs';
import fsp from 'fs/promises';
import path from 'path';
import { DownloadItem, Movie, Resolution, Show, TorrentCandidate } from '../types';
import { buildEpisodePath, buildMoviePath, sanitizeName } from './paths';
import { writeEpisodeNfos, writeMovieNfos, writeTvShowNfo } from './nfo';
import type { QualityRules } from './search';
import { checkMetadataQuality, resolutionRank } from './search';
import { probeVideoFile } from './video-probe';
import { patchTcpConnectUnicastIf } from './unicast-if';

// eslint-disable-next-line @typescript-eslint/no-var-requires
const WebTorrent = require('webtorrent') as any;

/** Valid playable media extensions (case-insensitive). */
const VALID_VIDEO_EXTS = new Set(['.mkv', '.mp4', '.avi', '.m4v', '.wmv', '.ts', '.mov']);
/** Also accepted when selecting the largest video from a torrent (legacy extras). */
const SELECT_VIDEO_EXTS = new Set([...VALID_VIDEO_EXTS, '.webm']);

const PROGRESS_THROTTLE_MS = 2500;
/** Cap peer sockets — too many TCP peers on Windows freeze the UI and cut download speed. */
const MAX_PEER_CONNS = 48;
/** Only this many torrents in WebTorrent at once; the rest stay queued. */
const MAX_ACTIVE_DOWNLOADS = 3;
/** Refresh peer/seeder counts while a torrent is active (even with 0 B/s). */
const PEER_STATS_MS = 3000;
/** Active download with no byte progress for this long → abandon and try next. */
const STUCK_NO_PROGRESS_MS = 60 * 60 * 1000;

type EpisodeStartOpts = {
  magnet: string;
  show: Show;
  libraryRoot: string;
  seasonNumber: number;
  episodeNumber: number;
  episodeTitle: string;
  candidates?: TorrentCandidate[];
  triedInfoHashes?: string[];
  notifyChatId?: number;
  telegramRequestId?: string;
  quality?: QualityRules;
  sourceTorrentPath?: string;
};

type MovieStartOpts = {
  magnet: string;
  movie: Movie;
  movieLibraryRoot: string;
  candidates?: TorrentCandidate[];
  triedInfoHashes?: string[];
  notifyChatId?: number;
  telegramRequestId?: string;
  quality?: QualityRules;
  sourceTorrentPath?: string;
};

type PendingJob = { kind: 'episode'; opts: EpisodeStartOpts } | { kind: 'movie'; opts: MovieStartOpts };


/**
 * Connected seeders from the WebTorrent swarm.
 * Prefer wire.isSeeder; fall back to full peer bitfield / peers actively uploading to us
 * (webtorrent often leaves isSeeder false until bitfields fully match).
 */
function countSeeders(torrent: any): number {
  const wires = torrent?.wires;
  if (!Array.isArray(wires) || wires.length === 0) return 0;
  let n = 0;
  const pieceCount =
    typeof torrent?.pieces?.length === 'number'
      ? torrent.pieces.length
      : typeof torrent?.bitfield?.buffer?.length === 'number'
        ? torrent.bitfield.buffer.length * 8
        : 0;
  for (const w of wires) {
    if (!w) continue;
    if (w.isSeeder) {
      n += 1;
      continue;
    }
    try {
      const peerPieces = w.peerPieces;
      if (peerPieces && pieceCount > 0 && typeof peerPieces.get === 'function') {
        let complete = true;
        // Cap scan to declared piece length; skip indices beyond peer bitfield.
        const max = Math.min(pieceCount, (peerPieces.buffer?.length || 0) * 8 || pieceCount);
        if (max > 0) {
          for (let i = 0; i < max; i++) {
            if (!peerPieces.get(i)) {
              complete = false;
              break;
            }
          }
          if (complete) {
            n += 1;
            continue;
          }
        }
      }
    } catch {
      // ignore bitfield probe errors
    }
    // Peer unchoked us and has sent data → treat as a seeder for UI/health.
    try {
      if (!w.peerChoking && typeof w.downloaded === 'number' && w.downloaded > 0) {
        n += 1;
      }
    } catch {
      // ignore
    }
  }
  return n;
}

export function isIgnorableTorrentSocketError(err: unknown): boolean {
  const s = err instanceof Error ? `${err.message}\n${err.stack || ''}` : String(err);
  return /no buffer space|ENOBUFS|UTP\.(bind|connect)|uv_udp_bind/i.test(s);
}

/** Extra public trackers appended on add for better peer discovery. */
export const DEFAULT_ANNOUNCE = [
  'udp://tracker.opentrackr.org:1337/announce',
  'udp://open.stealth.si:80/announce',
  'udp://tracker.openbittorrent.com:6969/announce',
  'udp://tracker.torrent.eu.org:451/announce',
  'udp://exodus.desync.com:6969/announce',
  'udp://tracker.moeking.me:6969/announce',
  'udp://tracker.dler.org:6969/announce',
  'udp://explodie.org:6969/announce',
  'udp://tracker1.bt.moack.co.kr:80/announce',
  'udp://tracker.theoks.net:6969/announce',
  'udp://open.demonii.com:1337/announce',
  'wss://tracker.openwebtorrent.com',
  'wss://tracker.btorrent.xyz',
  'wss://tracker.files.fm:7073/announce',
];

function pickVideoFile(files: Array<{ name: string; length: number; path: string }>) {
  const videos = files.filter((f) => SELECT_VIDEO_EXTS.has(path.extname(f.name).toLowerCase()));
  if (videos.length === 0) return files.sort((a, b) => b.length - a.length)[0];
  return videos.sort((a, b) => b.length - a.length)[0];
}

function hasValidVideo(files: Array<{ name: string }>): boolean {
  return files.some((f) => VALID_VIDEO_EXTS.has(path.extname(f.name).toLowerCase()));
}

/** True when primary file is .exe, or there is no valid video (e.g. exe-only). */
export function shouldRejectBadPayload(files: Array<{ name: string; length: number; path: string }>): boolean {
  if (!files.length) return true;
  if (!hasValidVideo(files)) return true;
  const best = pickVideoFile(files);
  if (!best) return true;
  const ext = path.extname(best.name).toLowerCase();
  return ext === '.exe' || !VALID_VIDEO_EXTS.has(ext);
}

function kbpsToBytesPerSec(kbps: number): number {
  // WebTorrent throttle* / downloadLimit use bytes/sec; -1 = unlimited
  if (!kbps || kbps <= 0) return -1;
  return Math.max(1, Math.round(kbps * 1024));
}

async function moveFileAsync(src: string, dest: string): Promise<void> {
  await fsp.mkdir(path.dirname(dest), { recursive: true });
  let destExists = false;
  try {
    await fsp.access(dest);
    destExists = true;
  } catch {
    // dest missing
  }
  if (!destExists) {
    try {
      await fsp.rename(src, dest);
    } catch {
      await fsp.copyFile(src, dest);
      try {
        await fsp.unlink(src);
      } catch {
        // ignore
      }
    }
    return;
  }
  // Safe replace: never delete the only library copy until the new file is in place.
  const ext = path.extname(dest) || '.mkv';
  const tmp = path.join(path.dirname(dest), `.nf-new-${process.pid}-${Date.now()}${ext}`);
  const bak = path.join(path.dirname(dest), `.nf-bak-${process.pid}-${Date.now()}${ext}`);
  try {
    try {
      await fsp.rename(src, tmp);
    } catch {
      await fsp.copyFile(src, tmp);
      try {
        await fsp.unlink(src);
      } catch {
        // ignore
      }
    }
    await fsp.rename(dest, bak);
    try {
      await fsp.rename(tmp, dest);
    } catch (err) {
      try {
        await fsp.rename(bak, dest);
      } catch {
        // ignore restore failure
      }
      throw err;
    }
    try {
      await fsp.unlink(bak);
    } catch {
      // ignore
    }
  } catch (err) {
    try {
      await fsp.unlink(tmp);
    } catch {
      // ignore
    }
    throw err;
  }
}

export const VPN_KILL_SWITCH_ERROR = 'VPN kill switch';

export interface EngineSettings {
  maxConnections?: number;
  maxDownloadSpeedKBps?: number;
  maxUploadSpeedKBps?: number;
  /** Bind outgoing torrent TCP sockets to this local IPv4 (VPN TUN/TAP). */
  bindAddress?: string | null;
  /** Windows adapter index for IP_UNICAST_IF (TAP/TUN). */
  bindIfIndex?: number | null;
  /** When true, no torrent sockets — pause active downloads (VPN kill switch). */
  vpnHold?: boolean;
  /** Staging folder: download here, then verify/rename/move into the library. */
  processFolder?: string | null;
}

export class DownloadEngine extends EventEmitter {
  private client: any = null;
  private items = new Map<string, DownloadItem>();
  private torrents = new Map<string, any>();
  private jobs = new Map<string, PendingJob>();
  private maxConns = MAX_PEER_CONNS;
  private maxDownloadSpeedKBps = 0;
  private maxUploadSpeedKBps = 0;
  private bindAddress: string | null = null;
  private bindIfIndex: number | null = null;
  private vpnHold = false;
  private processFolder: string | null = null;
  private netBindPatched = false;
  private lastProgressEmit = 0;
  private progressEmitTimer: NodeJS.Timeout | null = null;
  private peerStatsTimer: NodeJS.Timeout | null = null;
  /** Last observed downloaded bytes + timestamp for stuck detection. */
  private progressWatch = new Map<string, { bytes: number; at: number }>();

  /** Apply connection / speed / VPN bind settings. Safe to call before or after client exists. */
  applySettings(settings: EngineSettings): void {
    if (typeof settings.maxConnections === 'number' && settings.maxConnections > 0) {
      this.maxConns = Math.max(1, Math.min(MAX_PEER_CONNS, Math.floor(settings.maxConnections)));
    }
    if (typeof settings.maxDownloadSpeedKBps === 'number') {
      this.maxDownloadSpeedKBps = Math.max(0, Math.floor(settings.maxDownloadSpeedKBps));
    }
    if (typeof settings.maxUploadSpeedKBps === 'number') {
      this.maxUploadSpeedKBps = Math.max(0, Math.floor(settings.maxUploadSpeedKBps));
    }
    if ('bindAddress' in settings || 'bindIfIndex' in settings) {
      const nextAddr =
        'bindAddress' in settings
          ? settings.bindAddress
            ? String(settings.bindAddress)
            : null
          : this.bindAddress;
      const nextIf =
        'bindIfIndex' in settings
          ? settings.bindIfIndex && settings.bindIfIndex > 0
            ? Math.floor(settings.bindIfIndex)
            : null
          : this.bindIfIndex;
      this.bindIfIndex = nextIf;
      if (nextAddr !== this.bindAddress) {
        this.bindAddress = nextAddr;
        // Recreate client only when the bind IP changes. ifIndex is applied
        // per-socket via IP_UNICAST_IF — tearing down mid-download kills speed.
        this.destroyClientOnly();
      }
    }
    if (typeof settings.vpnHold === 'boolean' && settings.vpnHold !== this.vpnHold) {
      this.vpnHold = settings.vpnHold;
      if (this.vpnHold) this.engageKillSwitch();
      else this.releaseKillSwitch();
    }
    if ('processFolder' in settings) {
      const next = settings.processFolder ? String(settings.processFolder).trim() : '';
      this.processFolder = next || null;
    }
    if (this.client) {
      this.client.maxConns = this.maxConns;
      // webtorrent 1.9.7: client.throttleDownload / throttleUpload (bytes/sec, -1 = unlimited)
      this.client.throttleDownload(kbpsToBytesPerSec(this.maxDownloadSpeedKBps));
      this.client.throttleUpload(kbpsToBytesPerSec(this.maxUploadSpeedKBps));
    }
  }

  /** Patch net.connect in this process so outgoing torrent TCP uses localAddress. */
  private ensureNetBindPatch(): void {
    if (this.netBindPatched) return;
    // eslint-disable-next-line @typescript-eslint/no-var-requires
    const net = require('net') as typeof import('net');
    const self = this;
    const original = net.connect.bind(net);
    const patched = function patchedConnect(...args: any[]) {
      if (self.bindAddress) {
        if (args.length > 0 && typeof args[0] === 'object' && args[0] !== null && !Array.isArray(args[0])) {
          if (!args[0].localAddress) {
            args[0] = { ...args[0], localAddress: self.bindAddress };
          }
        } else if (typeof args[0] === 'number' && typeof args[1] === 'string') {
          return original({ port: args[0], host: args[1], localAddress: self.bindAddress }, ...args.slice(2));
        }
      }
      return original(...args);
    };
    (net as any).connect = patched;
    (net as any).createConnection = patched;
    patchTcpConnectUnicastIf(() => self.bindIfIndex);
    this.netBindPatched = true;
  }

  /** Destroy WebTorrent client without clearing download items (used on bind change). */
  private destroyClientOnly(): void {
    if (!this.client) return;
    try {
      const ids = [...this.torrents.keys()];
      for (const id of ids) {
        this.dropTorrent(id);
        const item = this.items.get(id);
        if (!item) continue;
        // Active slots often still report status "queued" until metadata arrives —
        // always put them back so pumpQueue can restart after bind changes.
        if (item.status === 'downloading' || item.status === 'queued') {
          item.status = this.vpnHold ? 'paused' : 'queued';
          item.downloadSpeed = 0;
          item.uploadSpeed = 0;
          item.numPeers = 0;
          item.numSeeders = 0;
          if (this.vpnHold) item.error = VPN_KILL_SWITCH_ERROR;
          else item.error = undefined;
        }
      }
      this.client.destroy(() => undefined);
    } catch {
      // ignore
    }
    this.client = null;
    this.stopPeerStatsTimer();
    this.emit('update', this.list());
    if (!this.vpnHold) this.pumpQueue();
  }

  private engageKillSwitch(): void {
    for (const [id, item] of this.items) {
      if (item.status !== 'downloading' && item.status !== 'queued') continue;
      this.dropTorrent(id);
      item.status = 'paused';
      item.downloadSpeed = 0;
      item.uploadSpeed = 0;
      item.numPeers = 0;
      item.numSeeders = 0;
      item.error = VPN_KILL_SWITCH_ERROR;
    }
    this.emitUpdateNow();
  }

  private releaseKillSwitch(): void {
    for (const item of this.items.values()) {
      if (item.status === 'paused' && item.error === VPN_KILL_SWITCH_ERROR) {
        item.status = 'queued';
        item.error = undefined;
      }
    }
    this.emitUpdateNow();
    this.pumpQueue();
  }

  private getClient() {
    if (!this.client) {
      this.ensureNetBindPatch();
      const downloadLimit = kbpsToBytesPerSec(this.maxDownloadSpeedKBps);
      const uploadLimit = kbpsToBytesPerSec(this.maxUploadSpeedKBps);
      // uTP (UDP) on Windows throws uncaught "no buffer space available" (ENOBUFS)
      // from utp-native when many peers connect. Always use TCP. When VPN-bound,
      // also disable DHT so peer traffic prefers TCP on the TUN/TAP/DCO IP.
      const opts: Record<string, unknown> = {
        maxConns: Math.min(this.maxConns, MAX_PEER_CONNS),
        downloadLimit,
        uploadLimit,
        utp: false,
      };
      if (this.bindAddress) {
        opts.dht = false;
      }
      this.client = new WebTorrent(opts);
      this.client.on('error', (err: Error) => {
        if (isIgnorableTorrentSocketError(err)) return;
        this.emit('engine-error', err.message);
      });
    }
    return this.client;
  }

  /** Throttle progress IPC so the renderer is not flooded every piece. */
  private emitProgressThrottled(): void {
    const now = Date.now();
    const due = now - this.lastProgressEmit >= PROGRESS_THROTTLE_MS;
    if (due) {
      this.lastProgressEmit = now;
      if (this.progressEmitTimer) {
        clearTimeout(this.progressEmitTimer);
        this.progressEmitTimer = null;
      }
      this.emit('update', this.list());
      return;
    }
    if (!this.progressEmitTimer) {
      const wait = PROGRESS_THROTTLE_MS - (now - this.lastProgressEmit);
      this.progressEmitTimer = setTimeout(() => {
        this.progressEmitTimer = null;
        this.lastProgressEmit = Date.now();
        this.emit('update', this.list());
      }, Math.max(50, wait));
    }
  }

  private emitUpdateNow(): void {
    if (this.progressEmitTimer) {
      clearTimeout(this.progressEmitTimer);
      this.progressEmitTimer = null;
    }
    this.lastProgressEmit = Date.now();
    this.emit('update', this.list());
  }

  private pumpQueue(): void {
    if (this.vpnHold) return;
    if (this.torrents.size >= MAX_ACTIVE_DOWNLOADS) {
      this.ensurePeerStatsTimer();
      return;
    }
    for (const [id, item] of this.items) {
      if (item.status !== 'queued' || this.torrents.has(id)) continue;
      const job = this.jobs.get(id);
      if (!job) continue;
      if (job.kind === 'episode') this.beginEpisode(id, item, job.opts);
      else this.beginMovie(id, item, job.opts);
      if (this.torrents.size >= MAX_ACTIVE_DOWNLOADS) break;
    }
    this.ensurePeerStatsTimer();
  }

  /** Re-run queue promotion (e.g. after settings / VPN hold clears / resume-from-disk). */
  kickQueue(): void {
    this.pumpQueue();
  }

  private stopPeerStatsTimer(): void {
    if (this.peerStatsTimer) {
      clearInterval(this.peerStatsTimer);
      this.peerStatsTimer = null;
    }
  }

  private ensurePeerStatsTimer(): void {
    if (this.torrents.size === 0) {
      this.stopPeerStatsTimer();
      return;
    }
    if (this.peerStatsTimer) return;
    this.peerStatsTimer = setInterval(() => this.refreshPeerStats(), PEER_STATS_MS);
    // Unref so the timer alone cannot keep a utility process alive forever.
    if (typeof this.peerStatsTimer.unref === 'function') this.peerStatsTimer.unref();
  }

  private refreshPeerStats(): void {
    if (this.torrents.size === 0) {
      this.stopPeerStatsTimer();
      return;
    }
    let changed = false;
    const stuckIds: string[] = [];
    const now = Date.now();
    for (const [id, torrent] of this.torrents) {
      const item = this.items.get(id);
      if (!item || (item.status !== 'downloading' && item.status !== 'queued')) continue;
      const peers = torrent.numPeers || 0;
      const seeders = countSeeders(torrent);
      const speed = torrent.downloadSpeed || 0;
      const up = torrent.uploadSpeed || 0;
      const progress = typeof torrent.progress === 'number' ? torrent.progress : item.progress;
      const downloaded =
        typeof torrent.downloaded === 'number'
          ? torrent.downloaded
          : Math.round((progress || 0) * (torrent.length || 0));
      const watch = this.progressWatch.get(id);
      if (!watch || downloaded > watch.bytes + 1024) {
        // Progress advanced (≥1 KiB) — reset stuck clock.
        this.progressWatch.set(id, { bytes: downloaded, at: now });
      } else if (now - watch.at >= STUCK_NO_PROGRESS_MS) {
        stuckIds.push(id);
      }
      if (
        item.numPeers !== peers ||
        item.numSeeders !== seeders ||
        item.downloadSpeed !== speed ||
        item.uploadSpeed !== up ||
        item.progress !== progress ||
        item.status !== 'downloading'
      ) {
        item.numPeers = peers;
        item.numSeeders = seeders;
        item.downloadSpeed = speed;
        item.uploadSpeed = up;
        item.progress = progress;
        // Slot taken ⇒ downloading (metadata may still be pending).
        item.status = 'downloading';
        changed = true;
      }
    }
    if (changed) this.emitProgressThrottled();
    for (const id of stuckIds) {
      const item = this.items.get(id);
      const torrent = this.torrents.get(id);
      if (!item || !torrent) continue;
      this.progressWatch.delete(id);
      void this.handleRejectExe(id, item, torrent, 'No progress for 1 hour (dead/stuck)');
    }
  }

  private dropTorrent(id: string, destroyStore = false): void {
    const torrent = this.torrents.get(id);
    if (!torrent) return;
    try {
      torrent.destroy({ destroyStore });
    } catch {
      try {
        torrent.destroy();
      } catch {
        // ignore
      }
    }
    this.torrents.delete(id);
    this.progressWatch.delete(id);
  }

  list(): DownloadItem[] {
    return Array.from(this.items.values());
  }

  getDownloadingKeys(): Set<string> {
    const keys = new Set<string>();
    for (const item of this.items.values()) {
      if (item.status === 'downloading' || item.status === 'queued' || item.status === 'paused') {
        keys.add(`${item.showId}:${item.seasonNumber}:${item.episodeNumber}`);
      }
    }
    return keys;
  }

  /** True if this SxxExx is already queued/downloading/paused/done (skip duplicate auto-dl). */
  hasEpisodeActivity(showId: number, season: number, episode: number): boolean {
    for (const item of this.items.values()) {
      if (
        item.showId === showId &&
        item.seasonNumber === season &&
        item.episodeNumber === episode &&
        (item.status === 'downloading' ||
          item.status === 'queued' ||
          item.status === 'paused' ||
          item.status === 'done')
      ) {
        return true;
      }
    }
    return false;
  }

  private selectVideoOnly(torrent: any): void {
    try {
      const files = torrent.files || [];
      if (!files.length) return;
      const mapped = files.map((f: any) => ({
        name: f.name,
        length: f.length,
        path: f.path,
        ref: f,
      }));
      const best = pickVideoFile(mapped);
      if (!best) return;
      for (const f of files) {
        try {
          f.deselect();
        } catch {
          // ignore
        }
      }
      const target = mapped.find((m: any) => m.name === best.name && m.length === best.length)?.ref;
      if (target) {
        try {
          target.select();
        } catch {
          // ignore
        }
      }
    } catch {
      // nice-to-have; never fail the download
    }
  }

  private workDir(id: string, fallback: string): string {
    if (!this.processFolder) return fallback;
    const dir = path.join(this.processFolder, sanitizeName(`nf-${id}`) || id);
    fs.mkdirSync(this.processFolder, { recursive: true });
    fs.mkdirSync(dir, { recursive: true });
    return dir;
  }

  private async cleanupWorkDir(dir: string): Promise<void> {
    if (!this.processFolder || !dir) return;
    const root = path.resolve(this.processFolder);
    const target = path.resolve(dir);
    const prefix = root.toLowerCase();
    const t = target.toLowerCase();
    if (t !== prefix && !t.startsWith(prefix + path.sep.toLowerCase()) && !t.startsWith(prefix + '/')) {
      return;
    }
    try {
      await fsp.rm(target, { recursive: true, force: true });
    } catch {
      // ignore
    }
  }

  private async assertQuality(
    filePath: string,
    fileSize: number,
    quality?: QualityRules
  ): Promise<{ ok: true; resolution: Resolution | null } | { ok: false; reason: string }> {
    const probe = await probeVideoFile(filePath);
    const res = probe.resolution;
    if (quality?.minimum && resolutionRank(res) < resolutionRank(quality.minimum)) {
      return {
        ok: false,
        reason: `Resolution ${res || `${probe.height || '?'}p`} is below minimum ${quality.minimum}`,
      };
    }
    if (quality?.minSizeMb && res) {
      const minMb = quality.minSizeMb[res] || 0;
      if (minMb > 0 && fileSize < minMb * 1024 * 1024) {
        return {
          ok: false,
          reason: `File too small for ${res} (${Math.round(fileSize / 1024 / 1024)} MB < ${minMb} MB)`,
        };
      }
    }
    return { ok: true, resolution: res };
  }

  private async handleRejectExe(id: string, item: DownloadItem, torrent: any, reason?: string): Promise<void> {
    const tried = new Set((item.triedInfoHashes || []).map((h) => h.toLowerCase()));
    if (item.infoHash) tried.add(item.infoHash.toLowerCase());
    const snapshot: DownloadItem = {
      ...item,
      status: 'error',
      error: reason || 'Rejected .exe / non-video payload',
      triedInfoHashes: Array.from(tried),
    };
    // Destroy torrent and delete downloaded files — do NOT mark Downloaded
    try {
      torrent.destroy({ destroyStore: true });
    } catch {
      try {
        torrent.destroy();
      } catch {
        // ignore
      }
    }
    this.torrents.delete(id);
    this.progressWatch.delete(id);
    this.jobs.delete(id);
    this.items.delete(id);
    const work = item.savePath;
    this.emitUpdateNow();
    this.emit('reject-exe', snapshot);
    this.pumpQueue();
    void this.cleanupWorkDir(work);
  }

  private async finalizeEpisodeDone(
    id: string,
    item: DownloadItem,
    torrent: any,
    opts: EpisodeStartOpts
  ): Promise<void> {
    const files = torrent.files.map((f: any) => ({
      name: f.name,
      length: f.length,
      path: path.join(torrent.path, f.path),
    }));

    if (shouldRejectBadPayload(files)) {
      await this.handleRejectExe(id, item, torrent);
      return;
    }

    const best = pickVideoFile(files);
    const src = best.path;
    const check = await this.assertQuality(src, best.length || 0, opts.quality);
    if (!check.ok) {
      await this.handleRejectExe(id, item, torrent, check.reason);
      return;
    }
    const ext = path.extname(best.name) || '.mkv';
    const finalPaths = buildEpisodePath(
      opts.show,
      opts.libraryRoot,
      opts.seasonNumber,
      opts.episodeNumber,
      opts.episodeTitle,
      ext
    );
    const dest = finalPaths.filePath;
    if (src !== dest) {
      try {
        await fsp.access(src);
        await moveFileAsync(src, dest);
      } catch {
        // if move fails, keep original path
      }
    }
    let nfoWritten: string[] = [];
    try {
      let videoForNfo = dest;
      try {
        await fsp.access(dest);
      } catch {
        videoForNfo = src;
      }
      nfoWritten = await writeEpisodeNfos({
        show: opts.show,
        seasonNumber: opts.seasonNumber,
        episodeNumber: opts.episodeNumber,
        episodeTitle: opts.episodeTitle,
        videoPath: videoForNfo,
      });
    } catch {
      nfoWritten = [];
    }
    await this.cleanupWorkDir(item.savePath);
    item.progress = 1;
    item.downloadSpeed = 0;
    item.status = 'done';
    item.savePath = dest;
    const snapshot = {
      ...item,
      downloadedResolution: check.resolution || undefined,
      nfoWritten,
    } as DownloadItem & {
      downloadedResolution?: Resolution;
      nfoWritten?: string[];
    };
    this.emit('done', snapshot);
    setImmediate(() => this.remove(id));
  }

  private async finalizeMovieDone(
    id: string,
    item: DownloadItem,
    torrent: any,
    opts: MovieStartOpts
  ): Promise<void> {
    const files = torrent.files.map((f: any) => ({
      name: f.name,
      length: f.length,
      path: path.join(torrent.path, f.path),
    }));

    if (shouldRejectBadPayload(files)) {
      await this.handleRejectExe(id, item, torrent);
      return;
    }

    const best = pickVideoFile(files);
    const src = best.path;
    const check = await this.assertQuality(src, best.length || 0, opts.quality);
    if (!check.ok) {
      await this.handleRejectExe(id, item, torrent, check.reason);
      return;
    }
    const ext = path.extname(best.name) || '.mkv';
    const finalPaths = buildMoviePath(opts.movie, opts.movieLibraryRoot, ext);
    const dest = finalPaths.filePath;
    if (src !== dest) {
      try {
        await fsp.access(src);
        await moveFileAsync(src, dest);
      } catch {
        // keep original
      }
    }
    let nfoWritten: string[] = [];
    try {
      let videoForNfo = dest;
      try {
        await fsp.access(dest);
      } catch {
        videoForNfo = src;
      }
      nfoWritten = await writeMovieNfos({
        movie: opts.movie,
        videoPath: videoForNfo,
        movieLibraryRoot: opts.movieLibraryRoot,
      });
    } catch {
      nfoWritten = [];
    }
    await this.cleanupWorkDir(item.savePath);
    item.progress = 1;
    item.downloadSpeed = 0;
    item.status = 'done';
    item.savePath = dest;
    const snapshot = {
      ...item,
      downloadedResolution: check.resolution || undefined,
      nfoWritten,
    } as DownloadItem & {
      downloadedResolution?: Resolution;
      nfoWritten?: string[];
    };
    this.emit('done', snapshot);
    setImmediate(() => this.remove(id));
  }

  async start(opts: EpisodeStartOpts): Promise<DownloadItem> {
    const id = `${opts.show.tmdbId}-S${opts.seasonNumber}E${opts.episodeNumber}-${Date.now()}`;
    const provisional = buildEpisodePath(
      opts.show,
      opts.libraryRoot,
      opts.seasonNumber,
      opts.episodeNumber,
      opts.episodeTitle,
      '.mkv'
    );
    // Season dir exists now — upsert tvshow.nfo early (also rewritten on finalize).
    void writeTvShowNfo(opts.show, path.dirname(provisional.seasonDir)).catch(() => undefined);
    const workDir = this.workDir(
      `${opts.show.tmdbId}-S${opts.seasonNumber}E${opts.episodeNumber}`,
      provisional.seasonDir
    );
    const item: DownloadItem = {
      id,
      infoHash: '',
      name: `${opts.show.name} S${String(opts.seasonNumber).padStart(2, '0')}E${String(opts.episodeNumber).padStart(2, '0')}`,
      showId: opts.show.tmdbId,
      showName: opts.show.name,
      seasonNumber: opts.seasonNumber,
      episodeNumber: opts.episodeNumber,
      episodeTitle: opts.episodeTitle,
      progress: 0,
      downloadSpeed: 0,
      uploadSpeed: 0,
      numPeers: 0,
      numSeeders: 0,
      status: 'queued',
      savePath: workDir,
      magnet: opts.magnet,
      sourceTorrentPath: opts.sourceTorrentPath,
      candidates: opts.candidates,
      triedInfoHashes: opts.triedInfoHashes ? [...opts.triedInfoHashes] : [],
      notifyChatId: opts.notifyChatId,
      telegramRequestId: opts.telegramRequestId,
    };
    this.items.set(id, item);
    this.jobs.set(id, { kind: 'episode', opts });
    this.emitUpdateNow();
    this.pumpQueue();
    return item;
  }

  private beginEpisode(id: string, item: DownloadItem, opts: EpisodeStartOpts): void {
    if (!opts?.magnet) {
      item.status = 'error';
      item.error = 'Missing magnet URI';
      this.emitUpdateNow();
      return;
    }
    const client = this.getClient();
    try {
      const torrent = client.add(opts.magnet, { path: item.savePath, announce: DEFAULT_ANNOUNCE }, (t: any) => {
        item.infoHash = t.infoHash;
        item.status = 'downloading';
        item.name = t.name || item.name;
        this.emitUpdateNow();
      });
      this.torrents.set(id, torrent);
      // Slot is active — show Downloading immediately (don't wait for metadata).
      item.status = 'downloading';
      item.error = undefined;
      this.emitUpdateNow();
      this.ensurePeerStatsTimer();
      torrent.on('ready', () => {
        if (torrent.infoHash && !item.infoHash) item.infoHash = torrent.infoHash;
        if (torrent.name) item.name = torrent.name;
        const mapped = (torrent.files || []).map((f: any) => ({
          name: f.name,
          length: f.length,
          path: path.join(torrent.path, f.path),
        }));
        if (mapped.length && shouldRejectBadPayload(mapped)) {
          void this.handleRejectExe(id, item, torrent);
          return;
        }
        const bestVideo = pickVideoFile(mapped);
        if (bestVideo && opts.quality) {
          const preCheck = checkMetadataQuality(
            bestVideo.name,
            bestVideo.length,
            torrent.name || item.name || '',
            opts.quality
          );
          if (!preCheck.ok) {
            void this.handleRejectExe(id, item, torrent, preCheck.reason);
            return;
          }
        }
        this.selectVideoOnly(torrent);
      });
      torrent.on('download', () => {
        item.progress = torrent.progress;
        item.downloadSpeed = torrent.downloadSpeed;
        item.uploadSpeed = torrent.uploadSpeed;
        item.numPeers = torrent.numPeers;
        item.numSeeders = countSeeders(torrent);
        item.status = 'downloading';
        this.emitProgressThrottled();
      });
      torrent.on('done', () => {
        void this.finalizeEpisodeDone(id, item, torrent, opts).catch((err) => {
          item.status = 'error';
          item.error = err instanceof Error ? err.message : String(err);
          this.dropTorrent(id);
          this.emitUpdateNow();
          this.pumpQueue();
        });
      });
      torrent.on('error', (err: Error) => {
        item.status = 'error';
        item.error = err.message;
        this.dropTorrent(id);
        this.emitUpdateNow();
        this.pumpQueue();
      });
    } catch (err) {
      item.status = 'error';
      item.error = err instanceof Error ? err.message : String(err);
      this.emitUpdateNow();
      this.pumpQueue();
    }
  }

  /** True if this movie is already queued/downloading/paused/done. */
  hasMovieActivity(movieId: number): boolean {
    for (const item of this.items.values()) {
      if (
        item.kind === 'movie' &&
        item.movieId === movieId &&
        (item.status === 'downloading' ||
          item.status === 'queued' ||
          item.status === 'paused' ||
          item.status === 'done')
      ) {
        return true;
      }
    }
    return false;
  }

  getDownloadingMovieIds(): Set<number> {
    const ids = new Set<number>();
    for (const item of this.items.values()) {
      if (
        item.kind === 'movie' &&
        item.movieId != null &&
        (item.status === 'downloading' || item.status === 'queued' || item.status === 'paused')
      ) {
        ids.add(item.movieId);
      }
    }
    return ids;
  }

  async startMovie(opts: MovieStartOpts): Promise<DownloadItem> {
    const id = `movie-${opts.movie.tmdbId}-${Date.now()}`;
    const provisional = buildMoviePath(opts.movie, opts.movieLibraryRoot, '.mkv');
    const workDir = this.workDir(`movie-${opts.movie.tmdbId}`, provisional.movieDir);
    const item: DownloadItem = {
      id,
      infoHash: '',
      name: opts.movie.title,
      showId: opts.movie.tmdbId,
      showName: opts.movie.title,
      seasonNumber: 0,
      episodeNumber: 0,
      episodeTitle: opts.movie.releaseYear ? String(opts.movie.releaseYear) : opts.movie.title,
      progress: 0,
      downloadSpeed: 0,
      uploadSpeed: 0,
      numPeers: 0,
      numSeeders: 0,
      status: 'queued',
      savePath: workDir,
      magnet: opts.magnet,
      sourceTorrentPath: opts.sourceTorrentPath,
      kind: 'movie',
      movieId: opts.movie.tmdbId,
      candidates: opts.candidates,
      triedInfoHashes: opts.triedInfoHashes ? [...opts.triedInfoHashes] : [],
      notifyChatId: opts.notifyChatId,
      telegramRequestId: opts.telegramRequestId,
    };
    this.items.set(id, item);
    this.jobs.set(id, { kind: 'movie', opts });
    this.emitUpdateNow();
    this.pumpQueue();
    return item;
  }

  private beginMovie(id: string, item: DownloadItem, opts: MovieStartOpts): void {
    if (!opts?.magnet) {
      item.status = 'error';
      item.error = 'Missing magnet URI';
      this.emitUpdateNow();
      return;
    }
    const client = this.getClient();
    try {
      const torrent = client.add(opts.magnet, { path: item.savePath, announce: DEFAULT_ANNOUNCE }, (t: any) => {
        item.infoHash = t.infoHash;
        item.status = 'downloading';
        item.name = t.name || item.name;
        this.emitUpdateNow();
      });
      this.torrents.set(id, torrent);
      item.status = 'downloading';
      item.error = undefined;
      this.emitUpdateNow();
      this.ensurePeerStatsTimer();
      torrent.on('ready', () => {
        if (torrent.infoHash && !item.infoHash) item.infoHash = torrent.infoHash;
        if (torrent.name) item.name = torrent.name;
        const mapped = (torrent.files || []).map((f: any) => ({
          name: f.name,
          length: f.length,
          path: path.join(torrent.path, f.path),
        }));
        if (mapped.length && shouldRejectBadPayload(mapped)) {
          void this.handleRejectExe(id, item, torrent);
          return;
        }
        const bestVideo = pickVideoFile(mapped);
        if (bestVideo && opts.quality) {
          const preCheck = checkMetadataQuality(
            bestVideo.name,
            bestVideo.length,
            torrent.name || item.name || '',
            opts.quality
          );
          if (!preCheck.ok) {
            void this.handleRejectExe(id, item, torrent, preCheck.reason);
            return;
          }
        }
        this.selectVideoOnly(torrent);
      });
      torrent.on('download', () => {
        item.progress = torrent.progress;
        item.downloadSpeed = torrent.downloadSpeed;
        item.uploadSpeed = torrent.uploadSpeed;
        item.numPeers = torrent.numPeers;
        item.numSeeders = countSeeders(torrent);
        item.status = 'downloading';
        this.emitProgressThrottled();
      });
      torrent.on('done', () => {
        void this.finalizeMovieDone(id, item, torrent, opts).catch((err) => {
          item.status = 'error';
          item.error = err instanceof Error ? err.message : String(err);
          this.dropTorrent(id);
          this.emitUpdateNow();
          this.pumpQueue();
        });
      });
      torrent.on('error', (err: Error) => {
        item.status = 'error';
        item.error = err.message;
        this.dropTorrent(id);
        this.emitUpdateNow();
        this.pumpQueue();
      });
    } catch (err) {
      item.status = 'error';
      item.error = err instanceof Error ? err.message : String(err);
      this.emitUpdateNow();
      this.pumpQueue();
    }
  }


  /**
   * Re-queue a persisted incomplete download after app restart/update.
   * Reuses the same savePath so WebTorrent resumes from existing files.
   */
  async restore(item: DownloadItem, opts: EpisodeStartOpts | MovieStartOpts): Promise<DownloadItem> {
    if (this.items.has(item.id)) {
      // Ensure job exists (e.g. after utilityProcess restart) and promote if possible.
      const existing = this.items.get(item.id)!;
      if (!this.jobs.has(item.id)) {
        if (existing.kind === 'movie' || (opts as MovieStartOpts).movie) {
          this.jobs.set(item.id, { kind: 'movie', opts: opts as MovieStartOpts });
        } else {
          this.jobs.set(item.id, { kind: 'episode', opts: opts as EpisodeStartOpts });
        }
      }
      if (existing.status !== 'paused' && !this.vpnHold) this.pumpQueue();
      return existing;
    }
    const isMovie = item.kind === 'movie' || !!(opts as MovieStartOpts).movie;
    const restored: DownloadItem = {
      ...item,
      downloadSpeed: 0,
      uploadSpeed: 0,
      numPeers: 0,
      numSeeders: 0,
      status: item.status === 'paused' ? 'paused' : 'queued',
      error: item.status === 'paused' && item.error === VPN_KILL_SWITCH_ERROR ? item.error : undefined,
      magnet: item.magnet || (opts as EpisodeStartOpts).magnet || '',
    };
    if (!restored.magnet) {
      restored.status = 'error';
      restored.error = 'Missing magnet URI';
      this.items.set(restored.id, restored);
      this.emitUpdateNow();
      return restored;
    }
    this.items.set(restored.id, restored);
    if (isMovie) {
      restored.kind = 'movie';
      this.jobs.set(restored.id, { kind: 'movie', opts: opts as MovieStartOpts });
    } else {
      this.jobs.set(restored.id, { kind: 'episode', opts: opts as EpisodeStartOpts });
    }
    this.emitUpdateNow();
    if (restored.status !== 'paused' && !this.vpnHold) this.pumpQueue();
    return restored;
  }


  pause(id: string): void {
    const item = this.items.get(id);
    if (!item) return;
    const hadTorrent = this.torrents.has(id);
    this.dropTorrent(id);
    this.progressWatch.delete(id);
    item.status = 'paused';
    item.downloadSpeed = 0;
    item.uploadSpeed = 0;
    item.numPeers = 0;
    item.numSeeders = 0;
    this.emitUpdateNow();
    if (hadTorrent) this.pumpQueue();
    this.ensurePeerStatsTimer();
  }

  resume(id: string): void {
    const item = this.items.get(id);
    if (!item || !this.jobs.get(id)) return;
    if (this.vpnHold) {
      item.status = 'paused';
      item.error = VPN_KILL_SWITCH_ERROR;
      this.emitUpdateNow();
      return;
    }
    item.status = 'queued';
    item.error = undefined;
    this.emitUpdateNow();
    this.pumpQueue();
  }

  /** Remove from queue and destroy torrent (keep files on disk). */
  remove(id: string): void {
    this.dropTorrent(id);
    this.progressWatch.delete(id);
    this.jobs.delete(id);
    if (this.items.delete(id)) {
      this.emitUpdateNow();
    }
    this.pumpQueue();
  }

  cancel(id: string): void {
    this.remove(id);
  }

  destroy(): void {
    if (this.progressEmitTimer) {
      clearTimeout(this.progressEmitTimer);
      this.progressEmitTimer = null;
    }
    this.stopPeerStatsTimer();
    if (this.client) {
      this.client.destroy();
      this.client = null;
    }
    this.torrents.clear();
    this.jobs.clear();
    this.items.clear();
    this.progressWatch.clear();
  }
}

