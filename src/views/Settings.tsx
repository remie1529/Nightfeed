import { useEffect, useRef, useState, type ReactNode } from 'react';
import type { AppSettings, Resolution, TelegramStatus, TorrentSources, UpdateStatus, VpnStatus, WebPortalStatus } from '../lib/types';
import FolderScanImport from '../components/FolderScanImport';
import { DEFAULT_SETTINGS, DEFAULT_TORRENT_SOURCES } from '../lib/types';

const defaultSources: TorrentSources = { ...DEFAULT_TORRENT_SOURCES };

function parseNonNegInt(raw: string, fallback = 0): number {
  const n = parseInt(raw, 10);
  return Number.isFinite(n) ? Math.max(0, n) : fallback;
}

const GENERAL_SOURCE_OPTIONS: Array<{ id: keyof TorrentSources; label: string; hint: string }> = [
  { id: 'apibay', label: 'Apibay', hint: 'Pirate Bay JSON API' },
  { id: 'knaben', label: 'Knaben', hint: 'Meta-search JSON API' },
  { id: 'yourbittorrent', label: 'YourBittorrent', hint: 'Public search JSON' },
  { id: 'torrentfunk', label: 'TorrentFunk', hint: 'Public search JSON' },
  { id: 'torrentz', label: 'Torrentz', hint: 'Search RSS with info hashes' },
  { id: 'torrentscsv', label: 'Torrents.csv', hint: 'Open dump search API' },
  { id: 'eztv', label: 'EZTV', hint: 'TV via IMDb id' },
  { id: 'yts', label: 'YTS', hint: 'YIFY movie API' },
  { id: 'therarbg', label: 'TheRarBG', hint: 'Public JSON (+ TGX mirrors)' },
  { id: 'torrentdownloads', label: 'TorrentDownloads', hint: 'Public search RSS' },
  { id: 'solidtorrents', label: 'SolidTorrents', hint: 'BitSearch JSON API' },
  { id: 'torrentdownload', label: 'TorrentDownload.info', hint: 'Public search RSS' },
  { id: 'tpbmirror', label: 'TPB Mirror', hint: 'Pirate Bay HTML mirrors' },
  { id: 'limetorrents', label: 'LimeTorrents', hint: 'Public RSS + magnets' },
  { id: 'jackett', label: 'Jackett', hint: 'Self-hosted (optional)' },
];

const ANIME_SOURCE_OPTIONS: Array<{ id: keyof TorrentSources; label: string; hint: string }> = [
  { id: 'nyaa', label: 'Nyaa', hint: 'Anime/raw RSS' },
  { id: 'tokyotosho', label: 'Tokyo Toshokan', hint: 'Anime RSS + magnets' },
  { id: 'animetosho', label: 'AnimeTosho', hint: 'Anime JSON feed' },
  { id: 'bangumi', label: 'Bangumi.moe', hint: 'Anime JSON' },
  { id: 'mikan', label: 'Mikan', hint: 'Anime RSS' },
  { id: 'dmhy', label: 'DMHY', hint: 'Anime RSS' },
  { id: 'acgnx', label: 'ACGNX', hint: 'Anime RSS' },
  { id: 'subsplease', label: 'SubsPlease', hint: 'Anime JSON' },
  { id: 'sukebei', label: 'Sukebei', hint: 'Nyaa NSFW' },
];

const SOURCE_OPTIONS = [...GENERAL_SOURCE_OPTIONS, ...ANIME_SOURCE_OPTIONS];

function LibraryRootsEditor({
  roots,
  onChange,
}: {
  roots: string[];
  onChange: (next: string[]) => void;
}) {
  const [dragIdx, setDragIdx] = useState<number | null>(null);

  const addFolder = async () => {
    const folder = await window.torrentAPI.pickLibraryFolder();
    if (!folder) return;
    if (roots.some((r) => r.toLowerCase() === folder.toLowerCase())) return;
    onChange([...roots, folder]);
  };

  const move = (from: number, to: number) => {
    if (to < 0 || to >= roots.length) return;
    const next = [...roots];
    const [item] = next.splice(from, 1);
    next.splice(to, 0, item);
    onChange(next);
  };

  return (
    <div>
      {roots.map((root, i) => (
        <div
          key={i}
          className="root-row"
          draggable
          onDragStart={() => setDragIdx(i)}
          onDragOver={(e) => e.preventDefault()}
          onDrop={() => {
            if (dragIdx == null || dragIdx === i) return;
            move(dragIdx, i);
            setDragIdx(null);
          }}
        >
          <span className="root-handle" title="Drag to reorder">⋮⋮</span>
          {i === 0 ? <span className="root-badge">Default</span> : null}
          <input
            value={root}
            onChange={(e) => {
              const next = [...roots];
              next[i] = e.target.value;
              onChange(next);
            }}
          />
          <button type="button" onClick={() => onChange(roots.filter((_, j) => j !== i))}>
            Remove
          </button>
        </div>
      ))}
      <button type="button" onClick={() => void addFolder()} style={{ marginTop: 8 }}>
        Add folder…
      </button>
    </div>
  );
}

function SettingsSection({
  title,
  defaultOpen = false,
  children,
}: {
  title: string;
  defaultOpen?: boolean;
  children: ReactNode;
}) {
  const [open, setOpen] = useState(defaultOpen);
  return (
    <details
      className="settings-fold"
      open={open}
      onToggle={(e) => setOpen((e.currentTarget as HTMLDetailsElement).open)}
    >
      <summary className="settings-section">{title}</summary>
      <div className="settings-fold-body">{children}</div>
    </details>
  );
}

const empty: AppSettings = {
  ...DEFAULT_SETTINGS,
  torrentSources: { ...defaultSources },
};

function normalizeLoadedSettings(s: Partial<AppSettings> | null | undefined): AppSettings {
  const loaded: AppSettings = { ...empty, ...(s || {}) };
  loaded.torrentSources = {
    ...defaultSources,
    ...(loaded.torrentSources || {}),
  };
  if (!(loaded.telegramAdminChatIds || '').trim() && (loaded.telegramAllowedChatIds || '').trim()) {
    loaded.telegramAdminChatIds = loaded.telegramAllowedChatIds;
  }
  if (!loaded.libraryRoots?.length && loaded.libraryRoot) loaded.libraryRoots = [loaded.libraryRoot];
  if (!loaded.movieLibraryRoots?.length && loaded.movieLibraryRoot) {
    loaded.movieLibraryRoots = [loaded.movieLibraryRoot];
  }
  return loaded;
}

function AddonSettingsSection() {
  const [sections, setSections] = useState<Array<{
    addonId: string;
    addonName: string;
    fields: Array<{ id: string; label: string; type: string; description?: string }>;
    values: Record<string, string>;
  }>>([]);
  const [actionBusy, setActionBusy] = useState('');
  const [actionNote, setActionNote] = useState<Record<string, string>>({});

  const load = () => {
    window.torrentAPI.getAddonSettings?.()
      .then((rows: unknown) => setSections(Array.isArray(rows) ? rows as typeof sections : []))
      .catch(() => setSections([]));
  };

  useEffect(() => {
    load();
    return window.torrentAPI.onAddonsChanged?.(() => load());
  }, []);

  if (!sections.length) return null;

  return (
    <>
      {sections.map((section) => (
        <SettingsSection key={section.addonId} title={section.addonName} defaultOpen>
          {section.fields.map((field) => field.type === 'bool' ? (
            <div className="field" key={field.id}>
              <label className="toggle-row">
                <input
                  type="checkbox"
                  checked={section.values[field.id] !== '0'}
                  onChange={(e) => {
                    const value = e.target.checked ? '1' : '0';
                    setSections((prev) => prev.map((item) => (
                      item.addonId === section.addonId
                        ? { ...item, values: { ...item.values, [field.id]: value } }
                        : item
                    )));
                    void window.torrentAPI.setAddonSetting?.(section.addonId, field.id, value)
                      ?.catch(() => undefined);
                  }}
                />
                {field.label}
              </label>
              {field.description ? <div className="hint">{field.description}</div> : null}
            </div>
          ) : field.type === 'action' ? (
            <div className="field" key={field.id}>
              <button
                type="button"
                disabled={actionBusy === section.addonId + ':' + field.id}
                onClick={() => {
                  const key = section.addonId + ':' + field.id;
                  setActionBusy(key);
                  setActionNote((prev) => ({ ...prev, [key]: '' }));
                  void window.torrentAPI.runAddonSettingAction?.(section.addonId, field.id)
                    .then((message) => {
                      setActionNote((prev) => ({ ...prev, [key]: String(message || 'Done.') }));
                    })
                    .catch((err) => {
                      const message = err instanceof Error ? err.message : String(err);
                      setActionNote((prev) => ({ ...prev, [key]: message }));
                    })
                    .finally(() => setActionBusy(''));
                }}
              >
                {actionBusy === section.addonId + ':' + field.id ? 'Working…' : field.label}
              </button>
              {field.description ? <div className="hint">{field.description}</div> : null}
              {actionNote[section.addonId + ':' + field.id] ? (
                <div className="hint">{actionNote[section.addonId + ':' + field.id]}</div>
              ) : null}
            </div>
          ) : (
            <div className="field" key={field.id}>
              <label>{field.label}</label>
              <div className="row">
                <input
                  value={section.values[field.id] || ''}
                  onChange={(e) => {
                    const value = e.target.value;
                    setSections((prev) => prev.map((item) => (
                      item.addonId === section.addonId
                        ? { ...item, values: { ...item.values, [field.id]: value } }
                        : item
                    )));
                  }}
                  onBlur={(e) => {
                    void window.torrentAPI.setAddonSetting?.(section.addonId, field.id, e.target.value)
                      ?.catch(() => undefined);
                  }}
                  placeholder={field.type === 'folder' ? 'Choose a folder' : ''}
                />
                {field.type === 'folder' ? (
                  <button
                    type="button"
                    onClick={() => {
                      void (async () => {
                        const picked = await window.torrentAPI.pickLibraryFolder();
                        if (!picked) return;
                        await window.torrentAPI.setAddonSetting?.(section.addonId, field.id, picked);
                        load();
                      })();
                    }}
                  >
                    Browse
                  </button>
                ) : null}
              </div>
              {field.description ? <div className="hint">{field.description}</div> : null}
            </div>
          ))}
        </SettingsSection>
      ))}
    </>
  );
}

export default function SettingsView({ onOpenLog }: { onOpenLog?: () => void } = {}) {
  const [settings, setLocalState] = useState<AppSettings>(empty);
  const [loaded, setLoaded] = useState(false);
  const [saving, setSaving] = useState(false);
  const [saved, setSaved] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const dirtyRef = useRef(false);
  const savedTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const setLocal = (next: AppSettings) => {
    dirtyRef.current = true;
    setLocalState(next);
  };
  const [tgStatus, setTgStatus] = useState<TelegramStatus | null>(null);
  const [tgTestMsg, setTgTestMsg] = useState<string | null>(null);
  const [tgTesting, setTgTesting] = useState(false);
  const [appVersion, setAppVersion] = useState('—');
  const [updateStatus, setUpdateStatus] = useState<UpdateStatus | null>(null);
  const [updateBusy, setUpdateBusy] = useState(false);
  const [threadInfo, setThreadInfo] = useState<{
    searchWorkers?: number;
    searchUsingWorkers?: boolean;
    metadataWorker?: boolean;
    cpus?: number;
    torrentMode?: string;
    torrentDetail?: string;
  } | null>(null);
  const [backupBusy, setBackupBusy] = useState(false);
  const [backupMsg, setBackupMsg] = useState<string | null>(null);
  const [vpnStatus, setVpnStatus] = useState<VpnStatus | null>(null);
  const [vpnBusy, setVpnBusy] = useState(false);
  const [webPortalPassword, setWebPortalPassword] = useState('');
  const [portalStatus, setPortalStatus] = useState<WebPortalStatus | null>(null);
  const [mcpInfo, setMcpInfo] = useState<{
    running: boolean;
    url: string;
    token: string;
    bridgePath: string;
    error: string;
  } | null>(null);
  const [mcpCopied, setMcpCopied] = useState(false);

  const refreshTg = async () => {
    try {
      const s = (await window.torrentAPI.getTelegramStatus()) as TelegramStatus;
      setTgStatus(s);
    } catch {
      // ignore
    }
  };

  const refreshPortal = async () => {
    try {
      const s = (await window.torrentAPI.getWebPortalStatus?.()) as WebPortalStatus | undefined;
      if (s) setPortalStatus(s);
    } catch {
      // ignore
    }
  };

  const refreshMcp = async () => {
    try {
      const s = await window.torrentAPI.getMcpStatus?.();
      if (s) setMcpInfo(s as NonNullable<typeof mcpInfo>);
    } catch {
      // ignore
    }
  };

  const refreshVpn = async () => {
    try {
      const s = (await window.torrentAPI.getVpnStatus?.()) as VpnStatus;
      if (s) setVpnStatus(s);
    } catch {
      // ignore
    }
  };

  useEffect(() => {
    let cancelled = false;
    window.torrentAPI
      .getSettings()
      .then((s) => {
        if (cancelled) return;
        dirtyRef.current = false;
        setLocalState(normalizeLoadedSettings(s as AppSettings));
        setLoaded(true);
      })
      .catch((e) => {
        if (cancelled) return;
        setError(e instanceof Error ? e.message : String(e));
      });
    window.torrentAPI.getAppVersion?.().then((v) => { if (!cancelled) setAppVersion(String(v || '—')); }).catch(() => undefined);
    window.torrentAPI.getThreadInfo?.().then((info) => { if (!cancelled) setThreadInfo(info as typeof threadInfo); }).catch(() => undefined);
    window.torrentAPI.getUpdateStatus?.().then((s) => { if (!cancelled) setUpdateStatus(s as UpdateStatus); }).catch(() => undefined);
    refreshTg();
    void refreshVpn();
    void refreshPortal();
    void refreshMcp();
    const id = setInterval(() => {
      void refreshTg();
      void refreshVpn();
      void refreshPortal();
      void refreshMcp();
    }, 4000);
    const offSettings = window.torrentAPI.onSettingsChanged?.((s) => {
      if (cancelled || !s) return;
      const incoming = normalizeLoadedSettings(s as AppSettings);
      if (!dirtyRef.current) {
        setLocalState(incoming);
        setLoaded(true);
      } else {
        setLocalState((prev) => ({
          ...prev,
          mcpToken: incoming.mcpToken || prev.mcpToken,
          webPortalAdminPasswordHash: incoming.webPortalAdminPasswordHash || prev.webPortalAdminPasswordHash,
        }));
      }
    });
    const off = window.torrentAPI.onUpdateStatus?.((s) => setUpdateStatus(s as UpdateStatus));
    const offVpn = window.torrentAPI.onVpnStatus?.((s) => setVpnStatus(s as VpnStatus));
    return () => {
      cancelled = true;
      clearInterval(id);
      if (savedTimerRef.current) clearTimeout(savedTimerRef.current);
      offSettings?.();
      off?.();
      offVpn?.();
    };
  }, []);

  const save = async () => {
    if (!loaded || saving) return;
    setSaving(true);
    setError(null);
    setTgTestMsg(null);
    try {
      const payload: Record<string, unknown> = { ...settings };
      if (webPortalPassword.trim()) {
        payload.webPortalAdminPassword = webPortalPassword.trim();
      }
      // Never send session secret edits from UI; main owns it.
      delete payload.webPortalSessionSecret;
      // Public releases: clear unused githubToken leftover on save (no UI).
      payload.githubToken = '';
      const next = (await window.torrentAPI.setSettings(payload)) as AppSettings;
      dirtyRef.current = false;
      setLocalState(normalizeLoadedSettings(next));
      setWebPortalPassword('');
      setSaved(true);
      if (savedTimerRef.current) clearTimeout(savedTimerRef.current);
      savedTimerRef.current = setTimeout(() => {
        savedTimerRef.current = null;
        setSaved(false);
      }, 1800);
      await refreshTg();
      await refreshPortal();
      await refreshMcp();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setSaving(false);
    }
  };

  const exportBackup = async () => {
    setBackupBusy(true);
    setBackupMsg(null);
    setError(null);
    try {
      const res = (await window.torrentAPI.exportBackup()) as {
        ok?: boolean;
        canceled?: boolean;
        path?: string;
      };
      if (res?.canceled) {
        setBackupMsg(null);
        return;
      }
      if (res?.ok) setBackupMsg(`Backup exported to ${res.path}`);
      else setBackupMsg('Export failed');
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBackupBusy(false);
    }
  };

  const importBackup = async () => {
    const ok = window.confirm(
      'Replace ALL Nightfeed data with this backup?\n\n' +
        'This overwrites settings, TV shows, movies, episode overrides, and download queue state.\n' +
        'The backup file may contain secrets (Telegram token, FTP password).\n\n' +
        'This cannot be undone unless you export a backup first.'
    );
    if (!ok) return;
    setBackupBusy(true);
    setBackupMsg(null);
    setError(null);
    try {
      const res = (await window.torrentAPI.importBackup()) as {
        ok?: boolean;
        canceled?: boolean;
        shows?: number;
        movies?: number;
        path?: string;
      };
      if (res?.canceled) return;
      if (res?.ok) {
        setBackupMsg(
          `Backup imported (${res.shows ?? 0} shows, ${res.movies ?? 0} movies). Reloading settings…`
        );
        const s = (await window.torrentAPI.getSettings()) as AppSettings;
        dirtyRef.current = false;
        setLocalState(normalizeLoadedSettings(s));
        await refreshTg();
      } else {
        setBackupMsg('Import failed');
      }
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBackupBusy(false);
    }
  };

  const setSource = (id: keyof TorrentSources, checked: boolean) => {
    setLocal({
      ...settings,
      torrentSources: {
        ...defaultSources,
        ...settings.torrentSources,
        [id]: checked,
      },
    });
  };

  const sendTest = async () => {
    if (!loaded || tgTesting) return;
    setTgTesting(true);
    setTgTestMsg(null);
    try {
      await window.torrentAPI.setSettings({
        telegramEnabled: settings.telegramEnabled,
        telegramBotToken: settings.telegramBotToken,
        telegramAdminChatIds: settings.telegramAdminChatIds,
        telegramRequestChatIds: settings.telegramRequestChatIds,
        telegramDailyBriefing: settings.telegramDailyBriefing,
        telegramDailyBriefingHour: settings.telegramDailyBriefingHour,
      });
      const res = (await window.torrentAPI.sendTelegramTest()) as { ok: boolean; error?: string };
      setTgTestMsg(res.ok ? 'Test message sent.' : res.error || 'Test failed');
      await refreshTg();
    } catch (e) {
      setTgTestMsg(e instanceof Error ? e.message : String(e));
    } finally {
      setTgTesting(false);
    }
  };

  const checkUpdates = async () => {
    setUpdateBusy(true);
    try {
      await window.torrentAPI.setSettings({
        updateChannel: settings.updateChannel === 'beta' ? 'beta' : 'stable',
      });
      const s = (await window.torrentAPI.checkForUpdates()) as UpdateStatus;
      setUpdateStatus(s);
    } catch (e) {
      setUpdateStatus({
        checking: false,
        available: false,
        downloaded: false,
        progress: null,
        version: null,
        message: e instanceof Error ? e.message : String(e),
        error: e instanceof Error ? e.message : String(e),
      });
    } finally {
      setUpdateBusy(false);
    }
  };

  const importVpn = async () => {
    setVpnBusy(true);
    setError(null);
    try {
      const res = (await window.torrentAPI.importVpnConfig?.()) as {
        ok?: boolean;
        canceled?: boolean;
        configName?: string;
        settings?: AppSettings;
      };
      if (res?.canceled) return;
      if (res?.settings) {
        setLocal({
          ...empty,
          ...res.settings,
          torrentSources: { ...defaultSources, ...(res.settings.torrentSources || {}) },
        });
      }
      await refreshVpn();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setVpnBusy(false);
    }
  };

  const connectVpn = async () => {
    setVpnBusy(true);
    setError(null);
    try {
      // Persist username/password/toggles before connect (password never logged)
      await window.torrentAPI.setSettings(settings);
      const s = (await window.torrentAPI.connectVpn?.()) as VpnStatus;
      if (s) setVpnStatus(s);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
      await refreshVpn();
    } finally {
      setVpnBusy(false);
    }
  };

  const disconnectVpn = async () => {
    setVpnBusy(true);
    try {
      const s = (await window.torrentAPI.disconnectVpn?.()) as VpnStatus;
      if (s) setVpnStatus(s);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setVpnBusy(false);
    }
  };

  const tgLabel = (() => {
    if (!settings.telegramEnabled) return 'Disabled';
    if (tgStatus?.polling) return 'Connected (polling)';
    if (tgStatus?.lastError) return `Error: ${tgStatus.lastError}`;
    const admin = (settings.telegramAdminChatIds || settings.telegramAllowedChatIds || '').trim();
    const reqs = (settings.telegramRequestChatIds || '').trim();
    if (!settings.telegramBotToken || (!admin && !reqs)) {
      return 'Enabled — token / chat ids incomplete';
    }
    return 'Enabled — starting…';
  })();

  const enabledCount = SOURCE_OPTIONS.filter((o) => !!settings.torrentSources?.[o.id]).length;

  return (
    <div className="page page-settings">
      <div className="page-header">
        <div>
          <h1>Settings</h1>
          <p>TV & movie libraries, downloads, VPN, auto-download, startup, Telegram, web portal, logging, updates</p>
        </div>
        <div className="toolbar">
          {saved && <span style={{ color: 'var(--ok)' }}>Saved</span>}
          <button className="primary" onClick={save} disabled={!loaded || saving}>
            {saving ? 'Saving…' : 'Save'}
          </button>
        </div>
      </div>

      {error && <div className="error-banner">{error}</div>}

      <div className="settings-stack">
        <SettingsSection title="Library & quality">

        <div className="field">
          <label>TV library roots</label>
          <LibraryRootsEditor
            roots={settings.libraryRoots?.length ? settings.libraryRoots : settings.libraryRoot ? [settings.libraryRoot] : []}
            onChange={(libraryRoots) =>
              setLocal({ ...settings, libraryRoots, libraryRoot: libraryRoots[0] || '' })
            }
          />
          <div className="hint">
            Drag to reorder. The <strong>top</strong> folder is used for new shows. If a season folder already
            exists in any listed library, that location is reused.
            Episodes save as {'{Show}/Season XX/{Show} - SxxExx - Title.ext'}.
          </div>
        </div>

        <div className="field">
          <label>Movie library roots</label>
          <LibraryRootsEditor
            roots={
              settings.movieLibraryRoots?.length
                ? settings.movieLibraryRoots
                : settings.movieLibraryRoot
                  ? [settings.movieLibraryRoot]
                  : []
            }
            onChange={(movieLibraryRoots) =>
              setLocal({ ...settings, movieLibraryRoots, movieLibraryRoot: movieLibraryRoots[0] || '' })
            }
          />
          <div className="hint">
            Drag to reorder. The <strong>top</strong> folder is used for new movies. If {'{Title} ({Year})'} already
            exists in any listed library, that folder is reused.
          </div>
        </div>

        <div className="field">
          <label>Mass import from folders</label>
          <div className="row" style={{ gap: '0.6rem', flexWrap: 'wrap' }}>
            <FolderScanImport defaultScope="both" />
          </div>
          <div className="hint">
            Manual only — never runs on startup. Scans TV/movie library roots, previews matches (TVMaze / IMDb),
            then imports on confirm. Existing files are marked downloaded when paths match; nothing is moved or deleted.
          </div>
        </div>

        <div className="field">
          <label>Process folder (optional)</label>
          <div className="row">
            <input
              value={settings.processFolder || ''}
              onChange={(e) => setLocal({ ...settings, processFolder: e.target.value })}
              placeholder="Download here first, then verify and move"
            />
            <button
              type="button"
              onClick={async () => {
                const folder = await window.torrentAPI.pickLibraryFolder();
                if (folder) setLocal({ ...settings, processFolder: folder });
              }}
            >
              Browse
            </button>
          </div>
          <div className="hint">
            If set, Nightfeed downloads into this folder, checks the real video resolution and minimum
            size, renames the file, then moves it into the library. Leave empty to download straight into
            the library (checks still run). Needs <code>ffprobe</code> on PATH for a true resolution read;
            otherwise the filename is used.
          </div>
        </div>

        <div className="field">
          <label>Preferred TV resolution</label>
          <select
            value={settings.defaultResolution}
            onChange={(e) =>
              setLocal({ ...settings, defaultResolution: e.target.value as Resolution })
            }
          >
            <option value="720p">720p</option>
            <option value="1080p">1080p</option>
            <option value="2160p">2160p</option>
          </select>
        </div>

        <div className="field">
          <label>Minimum TV resolution</label>
          <select
            value={settings.minimumResolution || '720p'}
            onChange={(e) =>
              setLocal({ ...settings, minimumResolution: e.target.value as Resolution })
            }
          >
            <option value="720p">720p</option>
            <option value="1080p">1080p</option>
            <option value="2160p">2160p</option>
          </select>
          <div className="hint">Never auto-pick or keep a TV file below this. Preferred is tried first.</div>
        </div>

        <div className="field">
          <label>Preferred movie resolution</label>
          <select
            value={settings.defaultMovieResolution || settings.defaultResolution || '1080p'}
            onChange={(e) =>
              setLocal({ ...settings, defaultMovieResolution: e.target.value as Resolution })
            }
          >
            <option value="720p">720p</option>
            <option value="1080p">1080p</option>
            <option value="2160p">2160p</option>
          </select>
        </div>

        <div className="field">
          <label>Minimum movie resolution</label>
          <select
            value={settings.minimumMovieResolution || '720p'}
            onChange={(e) =>
              setLocal({ ...settings, minimumMovieResolution: e.target.value as Resolution })
            }
          >
            <option value="720p">720p</option>
            <option value="1080p">1080p</option>
            <option value="2160p">2160p</option>
          </select>
        </div>


        <div className="field">
          <label>Minimum seeders</label>
          <input
            type="number"
            min={0}
            max={500}
            value={settings.minSeeders ?? 8}
            onChange={(e) =>
              setLocal({
                ...settings,
                minSeeders: Math.max(0, Math.min(500, parseInt(e.target.value || '0', 10) || 0)),
              })
            }
          />
          <div className="hint">
            Auto-download and best-torrent pick skip releases below this seeder count (default 8).
            Ranking prefers your resolution first, then higher seeders.
            Episode torrents published before the air date are ignored when the upload date is known.
          </div>
        </div>

        <div className="field" style={{ gridColumn: '1 / -1' }}>
          <label>Remove from TV show results</label>
          <textarea
            rows={4}
            placeholder={'One word or phrase per line\ncam\nhindi'}
            value={settings.torrentBlockTv || ''}
            onChange={(e) => setLocal({ ...settings, torrentBlockTv: e.target.value })}
          />
          <div className="hint">
            Any TV torrent whose name contains one of these is hidden from Find and from auto-download.
          </div>
        </div>

        <div className="field" style={{ gridColumn: '1 / -1' }}>
          <label>Remove from movie results</label>
          <textarea
            rows={4}
            placeholder={'One word or phrase per line\ncastellano\nlektor\nverpeliculas\na la carrera'}
            value={settings.torrentBlockMovies || ''}
            onChange={(e) => setLocal({ ...settings, torrentBlockMovies: e.target.value })}
          />
          <div className="hint">
            Any movie torrent whose name contains one of these is hidden from Find and from auto-download.
            Use this for dubbed tags and site names that are not the film.
          </div>
        </div>

        <div className="field">
          <label>Minimum file size for TV shows (MB)</label>
          <div className="row" style={{ gap: 12, flexWrap: 'wrap' }}>
            {(['720p', '1080p', '2160p'] as const).map((key) => {
              const field =
                key === '720p'
                  ? 'minSizeMbTv720p'
                  : key === '1080p'
                    ? 'minSizeMbTv1080p'
                    : 'minSizeMbTv2160p';
              return (
                <label key={key} style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
                  <span className="hint" style={{ margin: 0 }}>{key}</span>
                  <input
                    type="number"
                    min={0}
                    style={{ width: 90 }}
                    value={settings[field] ?? 0}
                    onChange={(e) =>
                      setLocal({ ...settings, [field]: parseNonNegInt(e.target.value, 0) })
                    }
                  />
                </label>
              );
            })}
          </div>
          <div className="hint">0 = no extra size floor. Applied to TV search picks and after download.</div>
        </div>

        <div className="field">
          <label>Minimum file size for movies (MB)</label>
          <div className="row" style={{ gap: 12, flexWrap: 'wrap' }}>
            {(['720p', '1080p', '2160p'] as const).map((key) => {
              const field =
                key === '720p'
                  ? 'minSizeMbMovie720p'
                  : key === '1080p'
                    ? 'minSizeMbMovie1080p'
                    : 'minSizeMbMovie2160p';
              return (
                <label key={key} style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
                  <span className="hint" style={{ margin: 0 }}>{key}</span>
                  <input
                    type="number"
                    min={0}
                    style={{ width: 90 }}
                    value={settings[field] ?? 0}
                    onChange={(e) =>
                      setLocal({ ...settings, [field]: parseNonNegInt(e.target.value, 0) })
                    }
                  />
                </label>
              );
            })}
          </div>
          <div className="hint">0 = no extra size floor. Applied to movie search picks and after download.</div>
        </div>

        </SettingsSection>

        <SettingsSection title="Episode checks & auto-download">

        <div className="field">
          <label>Episode check interval (minutes)</label>
          <input
            type="number"
            min={0}
            value={settings.refreshIntervalMinutes}
            onChange={(e) =>
              setLocal({
                ...settings,
                refreshIntervalMinutes: parseNonNegInt(e.target.value, 0),
              })
            }
          />
          <div className="hint">Set 0 to disable automatic refresh. Manual “Check new episodes” always works.</div>
        </div>

        <div className="field">
          <label className="toggle-row">
            <input
              type="checkbox"
              checked={!!settings.autoDownload}
              onChange={(e) => setLocal({ ...settings, autoDownload: e.target.checked })}
            />
            <span>Auto-download new / missing episodes</span>
          </label>
          <div className="hint">
            After each refresh (timer or manual), search the preferred resolution and start in-app downloads.
            Skips ignored episodes, ones already queued, and torrents below your minimum seeders setting or the wrong
            resolution. Default: on.
            <br />
            <strong>Upgrade hunting:</strong> if an episode or movie was kept at the <em>minimum</em> resolution
            while preferred is higher, Nightfeed keeps watching and will queue the preferred release when a healthy
            torrent appears. The existing file is only replaced after the upgrade finishes and passes quality checks
            (the old copy is kept until then).
          </div>
        </div>

        <div className="field">
          <label>Auto-download delay between episodes (minutes)</label>
          <input
            type="number"
            min={0}
            value={settings.autoDownloadDelayMinutes}
            onChange={(e) =>
              setLocal({
                ...settings,
                autoDownloadDelayMinutes: parseNonNegInt(e.target.value, 0),
              })
            }
          />
          <div className="hint">Optional pause between starting each auto-download. 0 = minimal delay only.</div>
        </div>

        </SettingsSection>

        <SettingsSection title="Downloads (WebTorrent)">

        <div className="field">
          <label>Max peer connections</label>
          <input
            type="number"
            min={10}
            max={500}
            value={settings.maxConnections ?? 55}
            onChange={(e) =>
              setLocal({
                ...settings,
                maxConnections: Math.max(10, parseInt(e.target.value || '55', 10) || 55),
              })
            }
          />
          <div className="hint">
            Higher values can improve throughput when many peers are available. Default 55.
            Downloads use one Electron <code>utilityProcess</code> helper (piece hashing &amp; peers off the UI), with an automatic floater respawn if that helper dies.
            Library search uses a separate <code>worker_threads</code> pool (up to 4 / CPU cores) — that is unrelated to downloads.
            Progress IPC is throttled (~1s); download store writes are debounced so search stays responsive.
          </div>
        </div>

        <div className="field">
          <label>Max download speed (KiB/s)</label>
          <input
            type="number"
            min={0}
            value={settings.maxDownloadSpeedKBps ?? 0}
            onChange={(e) =>
              setLocal({
                ...settings,
                maxDownloadSpeedKBps: Math.max(0, parseInt(e.target.value || '0', 10) || 0),
              })
            }
          />
          <div className="hint">0 = unlimited. Applied via WebTorrent client.throttleDownload (bytes/s).</div>
        </div>

        <div className="field">
          <label>Max upload speed (KiB/s)</label>
          <input
            type="number"
            min={0}
            value={settings.maxUploadSpeedKBps ?? 0}
            onChange={(e) =>
              setLocal({
                ...settings,
                maxUploadSpeedKBps: Math.max(0, parseInt(e.target.value || '0', 10) || 0),
              })
            }
          />
          <div className="hint">0 = unlimited. Applied via WebTorrent client.throttleUpload (bytes/s).</div>
        </div>

        </SettingsSection>

        <SettingsSection title="FTP upload (optional)">

        <div className="field">
          <label className="toggle-row">
            <input
              type="checkbox"
              checked={!!settings.ftpEnabled}
              onChange={(e) => setLocal({ ...settings, ftpEnabled: e.target.checked })}
            />
            <span>Upload finished files to FTP</span>
          </label>
          <div className="hint">
            After a valid video is renamed into the library, upload a copy to your FTP server.
            Local success is kept even if FTP fails. Password is stored locally and never logged.
          </div>
        </div>

        {settings.ftpEnabled && (
          <>
            <div className="field">
              <label>FTP host</label>
              <input
                value={settings.ftpHost || ''}
                onChange={(e) => setLocal({ ...settings, ftpHost: e.target.value })}
                placeholder="ftp.example.com"
              />
            </div>
            <div className="field">
              <label>FTP port</label>
              <input
                type="number"
                min={1}
                max={65535}
                value={settings.ftpPort ?? 21}
                onChange={(e) =>
                  setLocal({
                    ...settings,
                    ftpPort: Math.min(65535, Math.max(1, parseInt(e.target.value || '21', 10) || 21)),
                  })
                }
              />
            </div>
            <div className="field">
              <label>FTP username</label>
              <input
                value={settings.ftpUser || ''}
                onChange={(e) => setLocal({ ...settings, ftpUser: e.target.value })}
                autoComplete="off"
              />
            </div>
            <div className="field">
              <label>FTP password</label>
              <input
                type="password"
                autoComplete="off"
                value={settings.ftpPassword || ''}
                onChange={(e) => setLocal({ ...settings, ftpPassword: e.target.value })}
              />
              <div className="hint">Never logged. Stored in local electron-store only.</div>
            </div>
            <div className="field">
              <label>Remote base path</label>
              <input
                value={settings.ftpRemoteBasePath || ''}
                onChange={(e) => setLocal({ ...settings, ftpRemoteBasePath: e.target.value })}
                placeholder="/media/TV or /media/Movies"
              />
              <div className="hint">
                One base directory for finished files (TV and/or movies). File is uploaded as{' '}
                {'{base}/{filename}'}.
              </div>
            </div>
          </>
        )}

        </SettingsSection>

        <SettingsSection title="VPN (OpenVPN)">

        <div className="field">
          <label className="toggle-row">
            <input
              type="checkbox"
              checked={!!settings.vpnEnabled}
              onChange={(e) => setLocal({ ...settings, vpnEnabled: e.target.checked })}
            />
            <span>Enable OpenVPN</span>
          </label>
          <div className="hint">
            <strong>Split tunnel:</strong> only torrent sockets bind to the VPN. Plex, port-forwarding, the
            browser, and whatismyipaddress.com should keep your normal ISP IP. <code>redirect-gateway</code> is
            ignored so the VPN does not become the PC default route. The first Connect after this update may
            show a one-time Administrator prompt so Windows will send those torrent sockets out the VPN
            (otherwise they cannot reach seeders). Nightfeed runs its own <code>openvpn.exe</code> (the OpenVPN
            GUI will not show this session). Install{' '}
            <a href="https://openvpn.net/community-downloads/" target="_blank" rel="noreferrer">OpenVPN Community</a>{' '}
            on this PC. Auto-connects on app start when an .ovpn is imported. After updating Nightfeed,
            Disconnect then Connect once so the new flags apply.
          </div>
        </div>

        {settings.vpnEnabled && (
          <>
            <div className="field">
              <label>.ovpn configuration</label>
              <div className="row" style={{ flexWrap: 'wrap', gap: 8 }}>
                <input
                  value={settings.vpnConfigName || settings.vpnConfigPath || ''}
                  readOnly
                  placeholder="No config imported"
                />
                <button type="button" onClick={() => void importVpn()} disabled={vpnBusy}>
                  {vpnBusy ? 'Working…' : 'Import .ovpn…'}
                </button>
              </div>
              <div className="hint">
                The .ovpn is copied into app userData together with relative <code>ca</code>/<code>cert</code>/
                <code>key</code> files from the same folder. Original path is not required after import.
              </div>
            </div>

            <div className="field">
              <label>VPN username (optional)</label>
              <input
                value={settings.vpnUsername || ''}
                onChange={(e) => setLocal({ ...settings, vpnUsername: e.target.value })}
                autoComplete="off"
              />
            </div>

            <div className="field">
              <label>VPN password (optional)</label>
              <input
                type="password"
                autoComplete="off"
                value={settings.vpnPassword || ''}
                onChange={(e) => setLocal({ ...settings, vpnPassword: e.target.value })}
              />
              <div className="hint">Never logged. Written to a restricted auth-user-pass file only while connecting.</div>
            </div>

            <div className="field">
              <label className="toggle-row">
                <input
                  type="checkbox"
                  checked={!!settings.vpnRequireForTorrents}
                  onChange={(e) => setLocal({ ...settings, vpnRequireForTorrents: e.target.checked })}
                />
                <span>Require VPN for torrent downloads</span>
              </label>
              <div className="hint">
                Kill switch: torrents cannot start or resume until OpenVPN is connected. If the VPN drops,
                active downloads pause immediately, admins get a Telegram alert, and a persistent notice
                stays in the bottom-right until the VPN is back.
              </div>
            </div>

            <div className="field">
              <label>VPN status</label>
              <div className="status-line">
                {vpnStatus
                  ? `${vpnStatus.state}${vpnStatus.message ? ` — ${vpnStatus.message}` : ''}`
                  : '—'}
              </div>
              {vpnStatus && (
                <div className="hint" style={{ marginTop: 6 }}>
                  OpenVPN: {vpnStatus.openvpnFound ? (vpnStatus.openvpnPath || 'found') : 'not found — install Community edition on this PC'}
                  {vpnStatus.bindAddress ? ` · torrent bind ${vpnStatus.bindAddress}` : ''}
                  {vpnStatus.bindIfIndex ? ` · if ${vpnStatus.bindIfIndex}` : ''}
                  {vpnStatus.routeNopull ? ' · split-tunnel' : ''}
                  {vpnStatus.launchMethod ? ` · ${vpnStatus.launchMethod}` : ''}
                </div>
              )}
              {vpnStatus?.lastError && (vpnStatus.state === 'error' || vpnStatus.state === 'disconnected') && (
                <div className="hint" style={{ marginTop: 6, color: 'var(--danger)' }}>
                  {vpnStatus.lastError}
                </div>
              )}
              {vpnStatus?.state === 'connecting' && vpnStatus.recentLog && (
                <div className="hint" style={{ marginTop: 6, fontFamily: 'ui-monospace, monospace', fontSize: 12 }}>
                  OpenVPN log: {vpnStatus.recentLog}
                </div>
              )}
              {(vpnStatus?.state === 'connecting' || vpnStatus?.state === 'error') && vpnStatus.logPath && (
                <div className="hint" style={{ marginTop: 6 }}>
                  Full OpenVPN log: <code>{vpnStatus.logPath}</code>
                  {vpnStatus.state === 'error' ? ' — fix the issue above, then Connect to retry.' : ' — still waiting for handshake (times out after ~75s).'}
                </div>
              )}
              {!vpnStatus?.bindAddress && vpnStatus?.state === 'connected' && (
                <div className="hint" style={{ color: 'var(--danger)' }}>
                  Connected but TUN/TAP IP not detected yet — torrent bind pending. Peer TCP binds when the
                  interface IP appears; until then traffic may use the default interface.
                </div>
              )}
              <div className="row" style={{ marginTop: 8, gap: 8, flexWrap: 'wrap' }}>
                <button
                  type="button"
                  className="primary"
                  onClick={() => void connectVpn()}
                  disabled={vpnBusy || !settings.vpnConfigPath}
                >
                  {vpnBusy ? 'Working…' : 'Connect'}
                </button>
                <button type="button" onClick={() => void disconnectVpn()} disabled={vpnBusy}>
                  Disconnect
                </button>
                <button
                  type="button"
                  onClick={() => void window.torrentAPI.detectOpenVpn?.().then((s) => setVpnStatus(s as VpnStatus))}
                  disabled={vpnBusy}
                >
                  Re-detect OpenVPN
                </button>
              </div>
              <div className="hint" style={{ marginTop: 8 }}>
                Limitation: WebTorrent peer TCP connections use <code>localAddress</code> bind to the VPN IP.
                DHT/uTP are disabled while bound. Tracker announces and metadata (TVMaze/IMDb) stay on the normal
                network. Changing VPN bind mid-download may require restarting that download.
              </div>
            </div>
          </>
        )}

        </SettingsSection>

        <SettingsSection title="Startup">

        <div className="field">
          <label className="toggle-row">
            <input
              type="checkbox"
              checked={!!settings.launchOnStartup}
              onChange={(e) => setLocal({ ...settings, launchOnStartup: e.target.checked })}
            />
            <span>Launch on Windows startup</span>
          </label>
          <div className="hint">
            Uses Electron openAtLogin. You may also need to allow “Nightfeed” under Windows Settings → Apps → Startup.
          </div>
        </div>

        <div className="field">
          <label className="toggle-row">
            <input
              type="checkbox"
              checked={!!settings.restartOnCrash}
              onChange={(e) => setLocal({ ...settings, restartOnCrash: e.target.checked })}
            />
            <span>Restart Nightfeed if it crashes</span>
          </label>
          <div className="hint">
            Registers a Windows Task Scheduler task (<code>NightfeedCrashRestart</code>) for your user
            (logged on, limited rights — no admin/SYSTEM). It checks every minute; if Nightfeed closed
            unexpectedly it is started again. Quitting normally does not restart it. Save to apply.
          </div>
        </div>

        </SettingsSection>

        <SettingsSection title="Metadata & search">

        <div className="field">
          <label>TV metadata</label>
          <input value="TVMaze (api.tvmaze.com) — free, no API key" disabled />
          <div className="hint">Show search and episode air dates come from TVMaze. IMDb ids are stored for EZTV. No signup required.</div>
        </div>

        <div className="field">
          <label>Movie metadata</label>
          <input value="IMDb.com (scraped) — free, no API key" disabled />
          <div className="hint">Movie search and title details (poster, year, runtime, plot, IMDb id) are scraped from IMDb. No signup or API key. TV stays on TVMaze.</div>
        </div>

        <div className="field">
          <label>Torrent sources ({enabledCount} enabled)</label>
          <div className="hint" style={{ marginBottom: 10 }}>
            Enable any combination. Searches query <strong>all enabled</strong> sources in parallel, merge/dedupe by
            infohash, and rank by <strong>preferred resolution first</strong>, then seeders. Auto-download will not
            start a torrent below your minimum seeders setting or below your minimum resolution. Ranking: preferred resolution first, then more seeders. Partial failures keep other sources’ hits.
          </div>
          <div className="source-grid">
            {GENERAL_SOURCE_OPTIONS.map((opt) => (
              <label key={opt.id} className="source-card toggle-row">
                <input
                  type="checkbox"
                  checked={!!settings.torrentSources?.[opt.id]}
                  onChange={(e) => setSource(opt.id, e.target.checked)}
                />
                <span className="source-card-text">
                  <span className="source-card-title">{opt.label}</span>
                  <span className="source-card-hint">{opt.hint}</span>
                </span>
              </label>
            ))}
          </div>
          <div className="hint" style={{ marginTop: 10 }}>
            Defaults: free public APIs on (YTS movies-only); Jackett optional.
          </div>
        </div>

        {settings.torrentSources?.jackett && (
          <>
            <div className="field">
              <label>Jackett URL</label>
              <input
                value={settings.jackettUrl}
                onChange={(e) => setLocal({ ...settings, jackettUrl: e.target.value })}
              />
            </div>
            <div className="field">
              <label>Jackett API key</label>
              <input
                type="password"
                value={settings.jackettApiKey}
                onChange={(e) => setLocal({ ...settings, jackettApiKey: e.target.value })}
              />
            </div>
          </>
        )}

        </SettingsSection>

        <SettingsSection title="Anime">

        <div className="field">
          <label>Anime torrent sources</label>
          <div className="hint" style={{ marginBottom: 10 }}>
            Optional anime-focused indexers. Searched in parallel with general torrent sources when enabled.
          </div>
          <div className="source-grid">
            {ANIME_SOURCE_OPTIONS.map((opt) => (
              <label key={opt.id} className="source-card toggle-row">
                <input
                  type="checkbox"
                  checked={!!settings.torrentSources?.[opt.id]}
                  onChange={(e) => setSource(opt.id, e.target.checked)}
                />
                <span className="source-card-text">
                  <span className="source-card-title">{opt.label}</span>
                  <span className="source-card-hint">{opt.hint}</span>
                </span>
              </label>
            ))}
          </div>
        </div>

        </SettingsSection>

        <SettingsSection title="Telegram">

        <div className="field">
          <label className="toggle-row">
            <input
              type="checkbox"
              checked={!!settings.telegramEnabled}
              onChange={(e) => setLocal({ ...settings, telegramEnabled: e.target.checked })}
            />
            <span>Enable Telegram bot</span>
          </label>
          <div className="hint">Polls api.telegram.org from the main process (no paid API). Save to start/stop.</div>
        </div>

        <div className="field">
          <label className="toggle-row">
            <input
              type="checkbox"
              checked={!!settings.telegramDailyBriefing}
              onChange={(e) => setLocal({ ...settings, telegramDailyBriefing: e.target.checked })}
            />
            <span>Daily download briefing</span>
          </label>
          <div className="row" style={{ marginTop: 8, gap: 8, alignItems: 'center' }}>
            <span className="hint" style={{ margin: 0 }}>Send at</span>
            <input
              type="number"
              min={0}
              max={23}
              style={{ width: 72 }}
              value={settings.telegramDailyBriefingHour ?? 9}
              onChange={(e) =>
                setLocal({
                  ...settings,
                  telegramDailyBriefingHour: Math.min(23, parseNonNegInt(e.target.value, 9)),
                })
              }
            />
            <span className="hint" style={{ margin: 0 }}>:00 local time, to admin chats</span>
          </div>
          <div className="hint">
            Lists what finished in the last 24 hours. If nothing completed, no message is sent.
          </div>
        </div>

        <div className="field">
          <label>Bot token (from @BotFather)</label>
          <input
            type="password"
            autoComplete="off"
            value={settings.telegramBotToken}
            onChange={(e) => setLocal({ ...settings, telegramBotToken: e.target.value })}
            placeholder="123456:ABC-DEF..."
          />
          <div className="hint">Stored locally in electron-store. Never logged.</div>
        </div>

        <div className="field">
          <label>Admin chat ID(s)</label>
          <input
            value={settings.telegramAdminChatIds || settings.telegramAllowedChatIds || ''}
            onChange={(e) =>
              setLocal({
                ...settings,
                telegramAdminChatIds: e.target.value,
                telegramAllowedChatIds: e.target.value,
              })
            }
            placeholder="e.g. 123456789"
          />
          <div className="hint">
            Comma-separated. Admins get approval notifications and full bot commands
            (/status /shows /movies /check /downloads /add /approve /deny /help).
            Paste the exact ID the bot replies with. Click <strong>Save</strong> after editing.
          </div>
        </div>

        <div className="field">
          <label>Requests chat ID(s)</label>
          <input
            value={settings.telegramRequestChatIds || ''}
            onChange={(e) => setLocal({ ...settings, telegramRequestChatIds: e.target.value })}
            placeholder="e.g. 987654321"
          />
          <div className="hint">
            Comma-separated. These users can only submit movie/TV requests
            (/request-show /request-movie &lt;name&gt;). Paste the exact ID from the bot reply.
            You must click <strong>Save</strong> or the lists will not load.
          </div>
        </div>

        <div className="field">
          <label>Bot status</label>
          <div className="status-line">{tgLabel}</div>
          <div className="hint">
            Loaded IDs — Admin: {tgStatus?.adminChatIdCount ?? 0}, Requests:{' '}
            {tgStatus?.requestChatIdCount ?? 0}
            {' '}(after Save). If counts stay 0, the lists did not stick.
          </div>
          {tgStatus?.lastOkAt && (
            <div className="hint">Last OK: {new Date(tgStatus.lastOkAt).toLocaleString()}</div>
          )}
          {tgStatus?.lastError && (
            <div className="hint" style={{ color: 'var(--danger)' }}>Last error: {tgStatus.lastError}</div>
          )}
          <div className="row" style={{ marginTop: 8 }}>
            <button onClick={sendTest} disabled={tgTesting || !settings.telegramBotToken}>
              {tgTesting ? 'Sending…' : 'Send test message'}
            </button>
            {tgTestMsg && (
              <span style={{ color: tgTestMsg.includes('sent') ? 'var(--ok)' : 'var(--danger)' }}>
                {tgTestMsg}
              </span>
            )}
          </div>
          <div className="hint" style={{ marginTop: 8 }}>
            Message the bot (DM or group) to see Your chat ID: … then paste that exact ID under
            Admin or Requests and click <strong>Save</strong>. Private chat IDs are usually positive;
            group/supergroup IDs are negative (start with -).
          </div>
        </div>

        </SettingsSection>

        <SettingsSection title="Web portal">

        <div className="field">
          <label className="toggle-row">
            <input
              type="checkbox"
              checked={!!settings.webPortalEnabled}
              onChange={(e) => setLocal({ ...settings, webPortalEnabled: e.target.checked })}
            />
            <span>Enable local web portal</span>
          </label>
          <div className="hint">
            Runs a small HTTP server from the app (no login on Request page). Save to start/stop.
          </div>
        </div>

        <div className="field">
          <label>Port</label>
          <input
            type="number"
            min={1}
            max={65535}
            value={settings.webPortalPort ?? 8787}
            onChange={(e) =>
              setLocal({ ...settings, webPortalPort: Number(e.target.value) || 8787 })
            }
          />
        </div>

        <div className="field">
          <label>Bind address</label>
          <select
            value={settings.webPortalBind === 'lan' ? 'lan' : 'localhost'}
            onChange={(e) =>
              setLocal({
                ...settings,
                webPortalBind: e.target.value === 'lan' ? 'lan' : 'localhost',
              })
            }
          >
            <option value="localhost">Localhost only (127.0.0.1)</option>
            <option value="lan">LAN (0.0.0.0)</option>
          </select>
          <div className="hint">
            Localhost is safer. LAN lets other devices on your network open the Request page.
          </div>
        </div>

        <div className="field">
          <label>Admin password</label>
          <input
            type="password"
            autoComplete="new-password"
            value={webPortalPassword}
            onChange={(e) => setWebPortalPassword(e.target.value)}
            placeholder={
              settings.webPortalAdminPasswordHash || portalStatus?.passwordSet
                ? '•••••••• (leave blank to keep)'
                : 'Set a password'
            }
          />
          <div className="hint">
            Stored as a hash only — plaintext is never logged. Required for /admin.
          </div>
        </div>

        <div className="field">
          <label>Portal URL</label>
          <div className="status-line">
            {portalStatus?.listening
              ? (portalStatus.urls || []).join(' · ') || `http://127.0.0.1:${settings.webPortalPort || 8787}/`
              : settings.webPortalEnabled
                ? portalStatus?.lastError
                  ? `Not listening — ${portalStatus.lastError}`
                  : 'Enabled — Save / wait for listen…'
                : 'Disabled'}
          </div>
          <div className="hint">
            Public request page: <code>/</code> or <code>/request</code>. Admin: <code>/admin</code> (password).
            {settings.webPortalBind === 'lan' ? ' On LAN, use this PC’s IP in the URL.' : ''}
          </div>
        </div>
        </SettingsSection>

        <SettingsSection title="Live TV (Plex)">
        <div className="field">
          <label className="toggle-row">
            <input
              type="checkbox"
              checked={!!settings.liveTvEnabled}
              onChange={(e) => setLocal({ ...settings, liveTvEnabled: e.target.checked })}
            />
            <span>Enable Live TV tuner for Plex</span>
          </label>
          <div className="hint">
            Nightfeed pretends to be an HDHomeRun so Plex Live TV &amp; DVR can use IPTV (M3U, Xtream, or a
            direct stream) plus a TV guide. <strong>Plex Pass required.</strong> A Live TV tab appears on the
            left after Save. Streams stay on your ISP path, not the torrent VPN.
          </div>
        </div>
        <div className="field">
          <label>Listen</label>
          <select
            value={settings.liveTvBind || 'lan'}
            onChange={(e) =>
              setLocal({ ...settings, liveTvBind: e.target.value === 'localhost' ? 'localhost' : 'lan' })
            }
          >
            <option value="lan">LAN (Plex on another PC)</option>
            <option value="localhost">This PC only</option>
          </select>
        </div>
        <div className="field">
          <label>Port</label>
          <input
            type="number"
            min={1}
            max={65535}
            value={settings.liveTvPort ?? 34400}
            onChange={(e) => setLocal({ ...settings, liveTvPort: Number(e.target.value) || 34400 })}
          />
        </div>
        <div className="field">
          <label>Tuners (simultaneous streams)</label>
          <input
            type="number"
            min={1}
            max={16}
            value={settings.liveTvTuners ?? 3}
            onChange={(e) => setLocal({ ...settings, liveTvTuners: Number(e.target.value) || 3 })}
          />
          <div className="hint">Match your IPTV provider’s connection limit. Each Plex watch or recording uses one.</div>
        </div>
        <div className="field">
          <label>Buffer</label>
          <select
            value={settings.liveTvBufferMode || 'memory'}
            onChange={(e) => {
              const v = e.target.value;
              setLocal({
                ...settings,
                liveTvBufferMode: v === 'off' || v === 'ffmpeg' ? v : 'memory',
              });
            }}
          >
            <option value="off">Off (direct proxy)</option>
            <option value="memory">Memory</option>
            <option value="ffmpeg">ffmpeg remux (needs ffmpeg on PATH)</option>
          </select>
        </div>
        <div className="field">
          <label>Buffer size (KB)</label>
          <input
            type="number"
            min={64}
            max={16384}
            value={settings.liveTvBufferKb ?? 1024}
            onChange={(e) => setLocal({ ...settings, liveTvBufferKb: Number(e.target.value) || 1024 })}
          />
        </div>
        <div className="field">
          <label className="toggle-row">
            <input
              type="checkbox"
              checked={settings.liveTvHideAdult !== false}
              onChange={(e) => setLocal({ ...settings, liveTvHideAdult: e.target.checked })}
            />
            <span>Hide adult groups when refreshing the playlist</span>
          </label>
        </div>
        <div className="field">
          <label className="toggle-row">
            <input
              type="checkbox"
              checked={settings.liveTvFakeEpgMissing !== false}
              onChange={(e) => setLocal({ ...settings, liveTvFakeEpgMissing: e.target.checked })}
            />
            <span>Fake EPG for channels with no guide mapping</span>
          </label>
          <div className="hint">
            Repeating “Live” blocks so Plex always has a guide. Per-channel Fake/EPG id is on the Live TV tab.
          </div>
        </div>
        <div className="field">
          <label>Fake EPG block length (minutes)</label>
          <select
            value={String(settings.liveTvFakeEpgMinutes || 60)}
            onChange={(e) => setLocal({ ...settings, liveTvFakeEpgMinutes: Number(e.target.value) || 60 })}
          >
            <option value="30">30</option>
            <option value="60">60</option>
            <option value="120">120</option>
          </select>
        </div>
        <div className="field">
          <label>Fake EPG days ahead</label>
          <input
            type="number"
            min={1}
            max={7}
            value={settings.liveTvFakeEpgDays ?? 2}
            onChange={(e) => setLocal({ ...settings, liveTvFakeEpgDays: Number(e.target.value) || 2 })}
          />
        </div>
        <div className="hint">
          Source (M3U / Xtream / direct URL), which channels go to Plex, and the Plex tuner/guide URLs are on
          the <strong>Live TV</strong> tab.
        </div>
        </SettingsSection>

        <SettingsSection title="AI agents (MCP)" defaultOpen>
      <div className="field">
        <label className="toggle-row">
          <input
            type="checkbox"
            checked={!!settings.mcpEnabled}
            onChange={(e) => setLocal({ ...settings, mcpEnabled: e.target.checked })}
          />
          Let AI agents control Nightfeed
        </label>
        <div className="hint">
          Listens on this computer only. Agents can search, add, and download. They cannot read bot tokens or passwords.
        </div>
      </div>
      <div className="field">
        <label>Port</label>
        <input
          type="number"
          value={settings.mcpPort || 47321}
          onChange={(e) => setLocal({ ...settings, mcpPort: Number(e.target.value) || 47321 })}
        />
      </div>
      <div className="field">
        <label>Token</label>
        <input readOnly value={settings.mcpToken || mcpInfo?.token || ''} />
        <div className="hint">Nightfeed creates this token. HTTP agents send it as Authorization: Bearer.</div>
      </div>
      <div className="toolbar" style={{ gap: 8, flexWrap: 'wrap' }}>
        <button
          type="button"
          onClick={() => {
            const bridge = mcpInfo?.bridgePath || '';
            const block = JSON.stringify({
              mcpServers: {
                nightfeed: { command: 'node', args: [bridge] },
              },
            }, null, 2);
            void navigator.clipboard.writeText(block);
            setMcpCopied(true);
            setTimeout(() => setMcpCopied(false), 1600);
          }}
        >
          {mcpCopied ? 'Copied' : 'Copy agent config'}
        </button>
      </div>
      {mcpInfo ? (
        <div className="hint">
          {mcpInfo.running ? `Running at ${mcpInfo.url}` : 'Turn this on and click Save settings.'}
          {mcpInfo.error ? ` ${mcpInfo.error}` : ''}
          {mcpInfo.bridgePath ? ` Bridge: ${mcpInfo.bridgePath}` : ''}
        </div>
      ) : null}
        </SettingsSection>

        <SettingsSection title="Updates" defaultOpen>
      <div className="field">
        <label>App version</label>
        <div className="status-line">v{appVersion}</div>
        <label style={{ marginTop: 12 }}>Release channel</label>
        <select
          value={settings.updateChannel === 'beta' ? 'beta' : 'stable'}
          onChange={(e) =>
            setLocal({
              ...settings,
              updateChannel: e.target.value === 'beta' ? 'beta' : 'stable',
            })
          }
          style={{ maxWidth: 320 }}
        >
          <option value="stable">Stable (Electron)</option>
          <option value="beta">Beta (Native Rust rewrite)</option>
        </select>
        <div className="hint">
          {settings.updateChannel === 'beta'
            ? 'Beta installs the native Rust version (v3.0.0-beta.x) when available. Your library and settings stay in the same folder so you can switch back to Stable anytime.'
            : 'Stable installs regular Electron releases (v2.4.x). Switch to Beta to try the native Rust rewrite when published.'}
        </div>
        <div className="row" style={{ marginTop: 8 }}>
          <button onClick={checkUpdates} disabled={updateBusy}>
            {updateBusy || updateStatus?.checking ? 'Checking…' : 'Check for updates'}
          </button>
          {updateStatus?.available && !updateStatus?.downloaded && (
            <button
              type="button"
              onClick={() => void window.torrentAPI.downloadUpdate?.()}
              disabled={updateBusy}
            >
              {typeof updateStatus.progress === 'number'
                ? `Downloading ${updateStatus.progress}%`
                : 'Download update'}
            </button>
          )}
          {updateStatus?.downloaded && (
            <button className="primary" onClick={() => window.torrentAPI.installUpdate?.()}>
              Restart &amp; install
            </button>
          )}
        </div>
        {updateStatus?.message && (
          <div className="hint" style={{ color: updateStatus.error ? 'var(--danger)' : 'var(--text-dim)' }}>
            {updateStatus.message}
          </div>
        )}
        <div className="hint">
          Packaged builds check GitHub Releases for remie1529/Nightfeed on startup and every 6 hours.
          A banner appears when an update is ready.
        </div>
      </div>

        </SettingsSection>


        <SettingsSection title="Logging">
      <div className="field">
        <label>Activity log</label>
        <div className="hint" style={{ marginBottom: 10 }}>
          Nightfeed records what it does (downloads, searches, library changes, monitor toggles,
          settings saves, Telegram approve/deny, errors, and VPN connect/disconnect state) with a
          date and time on each line. Logs are kept for about <strong>one week</strong>, then older
          files are removed automatically. Secrets and full magnet links are not written.
        </div>
        <div className="toolbar" style={{ gap: 8, flexWrap: 'wrap' }}>
          <button type="button" className="primary" onClick={() => onOpenLog?.()}>
            See log
          </button>
        </div>
      </div>
        </SettingsSection>

        <SettingsSection title="Backup" defaultOpen>
      <div className="field">
        <label>Export / import library &amp; settings</label>
        <div className="toolbar" style={{ gap: 8, flexWrap: 'wrap' }}>
          <button type="button" onClick={() => void exportBackup()} disabled={backupBusy}>
            {backupBusy ? 'Working…' : 'Export backup…'}
          </button>
          <button type="button" className="secondary" onClick={() => void importBackup()} disabled={backupBusy}>
            Import backup…
          </button>
        </div>
        <div className="hint">
          Exports a JSON file with settings, TV shows, movies, episode overrides, and download queue.
          The file includes secrets (Telegram bot token, FTP password) so you can restore
          everything — store it privately. Import replaces current data after confirmation.
        </div>
        {backupMsg && <div className="hint" style={{ color: 'var(--ok, #6c6)' }}>{backupMsg}</div>}
      </div>
        </SettingsSection>

        <AddonSettingsSection />

        <SettingsSection title="About Nightfeed" defaultOpen>
        <div style={{ color: 'var(--text-dim)', fontSize: '0.9rem', lineHeight: 1.55 }}>
          <p style={{ margin: '0 0 10px' }}>
            <strong style={{ color: 'var(--gold, #c9a227)' }}>Nightfeed</strong> is your desktop media
            library for TV shows and movies — charcoal chrome, gold accents, built for a self-hosted living room.
          </p>
          <ul style={{ margin: '0 0 10px', paddingLeft: '1.2rem' }}>
            <li>TV library via TVMaze and movies via IMDb scrape — no API keys required</li>
            <li>Embedded WebTorrent downloads with multi-source public torrent search</li>
            <li>Requests from the web portal or Telegram; approve or deny in-app</li>
            <li>OpenVPN torrent-only split tunnel so Plex and browsing keep your ISP IP</li>
            <li>Live TV / EPG for Plex, calendar week view, addon store, backup &amp; restore, folder scan import</li>
            <li>Multi-root libraries (UNC supported), FTP upload, quality gates, and auto-download</li>
          </ul>
          <p style={{ margin: '0 0 8px' }}>
            <strong>Made in cooperation with Grok AI.</strong>
          </p>
          {threadInfo && (
            <div style={{ marginTop: 8, opacity: 0.85, fontSize: '0.85rem' }}>
              Runtime: torrent search workers{' '}
              {threadInfo.searchUsingWorkers
                ? `on (${threadInfo.searchWorkers}/${threadInfo.cpus} CPUs)`
                : 'fallback in-process'}
              ; metadata search {threadInfo.metadataWorker ? 'worker on' : 'in-process'}; torrent engine{' '}
              {threadInfo.torrentMode || '—'}.
            </div>
          )}
        </div>
        </SettingsSection>
      </div>
    </div>
  );
}
