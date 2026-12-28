# Changelog

## 2.4.50

### Added
- Added a **Release channel** selector (`Stable (Electron)` vs `Beta (Native Rust rewrite)`) in **Settings → Updates** so users can opt into the pure-Rust Nightfeed beta (`v3.0.0-beta.x`) via the built-in updater and switch back to Stable Electron anytime
- Added the complete pure-Rust Nightfeed rewrite in `nightfeed-rs/` (`eframe`/`egui` native UI, `librqbit` BitTorrent engine with 0% pre-download size checks, OpenVPN split-tunnel + kill switch, HDHomeRun Live TV + XMLTV + ffmpeg GPU streaming, Telegram Bot, Web Request Portal, FTP upload, MCP server, and Addons) sharing `%APPDATA%\Nightfeed\torrent-data.json` losslessly with Electron

## 2.4.49

### Fixed
- Torrents that are below the configured minimum file size (or minimum resolution) are now rejected **before** downloading instead of after finishing 100%:
  - Movie **Download best** and MCP auto-pick (`downloadMovie` / `downloadEpisode`) now apply full quality rules (`minSizeMb`, minimum resolution, min seeders, junk filter) before starting and when building fallback candidates
  - WebTorrent now checks the main video file's exact byte size and labeled resolution as soon as torrent metadata arrives (`ready`, at 0% downloaded), immediately skipping undersized torrents even when an indexer omitted or misreported the size

## 2.4.48

### Improved & Fixed
- Movie posters now request crisp sized IMDb/Amazon CDN variants (~35–75 KB instead of raw 3–15 MB theatrical print files) and upgrade tiny thumbnails, fixing both slow loading and pixelated downscaling in the Movies tab
- Added viewport lazy-loading (`IntersectionObserver`) and shimmer loading states to posters so visible cards load immediately instead of waiting behind off-screen posters
- Added in-flight request deduplication, an 8-connection download concurrency cap, 12-second fetch timeouts, and automatic oversized-image downscaling to the poster cache
- Capped poster grid card width (`140–168px`, crisp `2:3` aspect ratio) so movie and show posters stay sharp on wide monitors

## 2.4.47

### Added & Improved
- Switched the project license to the open-source **MIT License**
- Live TV GPU encoder probing now tests `h264_nvenc`, `h264_qsv`, and `h264_amf` against the actual GPU (with software-decode + GPU-encode fallback for 10-bit/AV1 files) instead of assuming NVIDIA NVENC is present
- Live TV H.264 library files with DTS/TrueHD/Opus/FLAC audio now copy video directly (`-c:v copy -c:a aac`) instead of re-encoding video
- Live TV streams are now shared (fanned out) across multiple viewers tuning the same channel with a 2-second reconnect grace period to avoid IPTV 1-connection kicks and speed up Plex tuning
- Live TV UI improvements: editable custom library channels (channel #, icon, name, “Now playing”), per-channel **Test** button, **Enabled only** filter, dismissible stream errors, verified encoder & EPG counts, Xtream Port & optional XMLTV override fields, and flushing source edits before refreshing

### Fixed
- Custom “One show, in order” Live TV channels now play strictly in Season/Episode order instead of shuffling
- Custom library channels now probe and cache real media durations via `ffprobe`, keep continuous epoch-anchored schedules across midnight, advance cleanly if a file ends early instead of sending dead silence, and keep MPEG-TS timestamps monotonic across back-to-back files
- Live TV XMLTV now supports gzipped feeds (`.xml.gz` / `Content-Encoding: gzip`), persists large (>8 MB) guides compressed on disk across restarts, handles single-quoted attributes and XML entities, deduplicates shared EPG IDs, and indexes in O(N) time
- Live TV icon preview loading now scans the icon directory once instead of once per channel, `spawnFfmpeg` forwards all sanitized custom headers and waits for first bytes before sending HTTP `200`, HLS handles variant fMP4/AES-128 checks and live-edge starts, and `stop()` closes active keep-alive connections cleanly

## 2.4.46

### Fixed
- Updater waits 15 seconds after startup before running the first background check, automatically retries transient network errors (such as `net::ERR_NETWORK_CHANGED`), deduplicates overlapping update checks/downloads, and no longer leaves stale red network errors stuck in Settings after background checks

## 2.4.45

### Security
- Enabled Electron renderer sandboxing (`sandbox: true`), restricted external links to `http:`/`https:`, and blocked top-level navigation inside the app window
- Hardened the Web Request Portal with DOM XSS protection, URL/length validation, async `scrypt` login checks, login/request rate limiting, HMAC CSRF tokens + origin checks on admin actions, CSP and security headers, per-requester status isolation, and serialized server restarts
- Replaced shell-interpolated PowerShell zip extraction in Addons and Live TV ffmpeg setup with safe `.NET ZipFile` extraction that blocks Zip-Slip path traversal, tightened addon directory/symlink/manifest checks, blocked cross-addon Telegram command hijacking, and prevented HTTPS-to-HTTP download downgrades
- Redacted Telegram bot tokens and Jackett API keys across all error/log paths and enforced strict numeric Telegram chat IDs

### Improved & Fixed
- Added a root React Error Boundary with Reload / Continue recovery instead of a blank window on unexpected UI errors
- Added bounded in-memory poster caching, eliminated redundant remote poster fetches, and added clean fallback art on image load errors
- Paginated the Live TV channel table (100 rows/page), sped up bulk actions, fixed single-digit channel number editing, serialized channel saves, and preserved custom channel logo previews after refresh/save
- Fixed event listener leaks, rapid-log redraw lag, stale async responses across Show/Movie details, Calendar, Trailer, and Downloads, per-row busy states in Addons, addon back-button titles, and folder-scan import progress labels

## 2.4.44

### Fixed
- Background worker pools no longer hang on worker crashes, no longer permanently disable themselves on normal operational errors, and all pools terminate cleanly on quit
- Live TV streaming fixes: realtime pacing and backpressure on library channels, async codec probing (no main-thread freeze between episodes), upstream socket/buffer cleanup on disconnect, crash-safe HTTP handling, redirect caps, and preserving >8 MB XMLTV guides in memory
- MCP server now closes open SSE streams on shutdown instead of deadlocking stop/restart, and handles empty/null payloads and strict numeric/magnet validation cleanly
- Search timeouts now cover slow response bodies, year-titled movies (such as Blade Runner 2049 and 1917) are no longer falsely rejected, junk releases are filtered out of quality/upgrade lists, and manual torrent show/movie guessing handles episode titles and year-titled films
- Quit now flushes buffered logs and pending download state without respawning workers, music requests skip IMDb poster lookups, and concurrent request approvals are deduplicated

## 2.4.43

### Fixed
- Backup export and import now preserve Live TV channels (including custom library channels) and known episode resolutions, and re-sync services after restore
- Refreshing all shows no longer overwrites concurrent show additions, removals, edits, or finished episode downloads
- Loose movie files in a movie root folder now track independently instead of colliding during folder scans or local file lookup
- Settings Save waits until settings finish loading, folder-root inputs keep focus while typing, Telegram Test only saves Telegram fields, and numeric inputs guard against NaN / out-of-range ports
- Episode disk lookup no longer matches S1E1 against S1E10–S1E19, and Windows folder sanitization trims trailing dots and guards reserved names

## 2.4.42

### Changed
- Adding a magnet or torrent file adds the movie or show when it is not in the library yet. A name like “The Odyssey (2026)” is searched, added, and then downloaded

## 2.4.41

### Added
- Downloads has Add torrent. Paste a magnet or choose a .torrent file. Nightfeed matches the name to a show or movie already in the library, moves the video into that folder when the download finishes, and deletes the .torrent file

## 2.4.40

### Fixed
- A search for a numbered show such as 9-1-1 no longer accepts another series that only shares SxxExx. Short numbers have to be whole words, so “1997” and “2160p” no longer count as the show “9-1-1”

## 2.4.39

### Fixed
- The MCP token is created when Nightfeed starts and shown in Settings

## 2.4.38

### Fixed
- Nightfeed starts again. The MCP helper is packed inside the app instead of being loaded as a missing file

## 2.4.37

### Added
- Nightfeed can be controlled by an AI agent over MCP on this computer. Settings shows the switch, the token, and a config to copy. Agents can list and change the library, search torrents, and start downloads

## 2.4.36

### Changed
- A torrent chosen with Get is kept even when the file is smaller than the minimum size for that resolution. Download best and auto-download still use that minimum

## 2.4.35

### Added
- Music settings include “Link playlist as album”. Turn it off and a Spotify playlist download does not use the playlist name as the album
- Music settings include “Remove album from saved songs”, which clears that name on songs already in the folder and in the MP3 tag
- Addon settings can be a checkbox or a button

### Changed
- Music is no longer in the addon store

## 2.4.34

### Added
- Music is in the addon store. It adds a Music tab, a music folder on the Settings screen, and a song screen with cover, artist, album, year, and length
- A Spotify playlist or track link supplies the song list. yt-dlp saves each track as an MP3 in that folder
- Telegram admins use `/music` and `/music playlist <link>`. Request chats use `/request-music`. Approve it in Requests or with `/approve` and the download starts
- Addons can add their own Settings fields, submit requests, and register Telegram commands for admins, request chats, or both

### Changed
- Music 1.1.0 downloads yt-dlp and ffmpeg into Nightfeed’s app data when they are missing
- Music 1.2.0 tries a song up to three times when the file does not save, and finishes the MP3 itself if the first pass only saved the audio
- Music 1.3.0 skips a song that is already in the music folder, and uses each song’s own cover instead of the playlist image

## 2.4.33

### Added
- Addons can register an admin Telegram command
- Plex Media Server Control is in the addon store. It shows whether Plex is running, who is watching, and can start, stop, kill, or restart it. Telegram: /plex

## 2.4.32

### Changed
- When Nightfeed is using more than 2 GB and nothing is downloading, refreshing, or playing on Live TV, it restarts itself to release that memory

## 2.4.31

### Fixed
- A library refresh no longer freezes the app. The hunt was writing one log line per episode, and opening that log read the whole file

## 2.4.30

### Changed
- Each installed addon runs in its own background worker. The rest of Nightfeed keeps running if that addon crashes

## 2.4.29

### Fixed
- Downloads stay in the background worker. The packaged app could not load WebTorrent's dependencies there, so downloads ran in the window process instead

## 2.4.28

### Changed
- Addons has a Refresh button that checks the store for newer versions
- Installed addons no longer have a button that opens the addon page
- An installed addon with a newer store version has an Update button on that row

## 2.4.27

### Added
- Opening a show or movie that is not in the library yet still shows its metadata screen, with Add

## 2.4.26

### Fixed
- Addon pages show their content. The page script was blocked, so a tab such as Upcoming opened empty

## 2.4.25

### Added
- Addon pages can call back into the addon, and can open a show or movie that is already in the library

## 2.4.24

### Added
- The addon store shows Update when an approved addon version is higher than the installed one
- Update downloads that addon from GitHub and reloads it. Nightfeed itself is not updated

## 2.4.23

### Fixed
- An installed addon page is a tab in the left menu. Library count shows there while it is turned on

## 2.4.22

### Added
- Addons screen with an approved store and an installed-addon manager
- Install an addon from a zip or from addon.json
- Approved starter addon: Library count
- ADDONS.md explains how to build an addon and how it controls Nightfeed

## 2.4.21

### Removed
- The Upcoming tab, and the premiere list that fed it

## 2.4.20

### Added
- TorrentFunk search, using its public JSON API
- Torrentz search, using its RSS feed. Each result includes an info hash

## 2.4.19

### Added
- Settings has two block lists: one removes matching torrents from TV results, one from movie results
- A phrase matches the torrent name and is hidden from Find and from auto-download

### Fixed
- A translation stuck on the title, such as "The Runner (A la carrera)", is no longer treated as the film unless that whole name is the title

## 2.4.18

### Fixed
- Movie Find keeps a torrent only when the name is this film or an IMDb alternate title. A translation in parentheses, such as "Beast (La Bestia)", is dropped unless IMDb lists that name
- A full date or month in the torrent must be near this film's real release date. A wrong IMDb id in the name is dropped

## 2.4.17

### Fixed
- Movie Find requires the whole film title. A torrent that only contains one word of the name, such as "Beast Race" or "Heart of the Beast" for "The Beast", is dropped

## 2.4.16

### Fixed
- Movie Find drops torrents for a different film, even when the year in the title matches

## 2.4.15

### Added
- Trailer button on show and movie metadata screens
- Plays the IMDb trailer in a player inside Nightfeed

## 2.4.11

### Added
- Search box on the activity log

### Fixed
- Torrent search failures, such as an unreachable mirror or no matching torrents, are written to the activity log and no longer pop up in the corner
- A Live TV EPG id that was cleared stays empty after the playlist is refreshed
- The Nightfeed logo is used for the Windows taskbar and the desktop shortcut

## 2.4.10

### Fixed
- Custom Live TV channels are stored separately and survive playlist refresh and app updates
- The guide and the player use the same clock: a title stays on until its scheduled end, so the EPG matches what is playing

## 2.4.9

### Changed
- Movie Find list is sorted by torrent upload date, newest first
- Torrents whose title year is missing or not the movie’s release year are dropped (logged, not shown in the Find window)

## 2.4.8

### Changed
- Custom Live TV channels no longer transcode every file on the CPU
- H.264 movies and episodes are remuxed (`-c copy`)
- HEVC and other codecs are decoded and encoded on the GPU (CUDA, Quick Sync, or AMF). CPU encode is only a last resort, and it is capped at 2 threads

## 2.4.7

### Changed
- Custom Live TV channels transcode video on the GPU when ffmpeg has NVENC (NVIDIA), Quick Sync (Intel), or AMF (AMD). Audio is AAC. If the GPU encoder fails to start, that channel falls back to the CPU.

## 2.4.6

### Changed
- Custom Live TV channels install ffmpeg automatically into Nightfeed’s app data the first time one plays (if it is not already on the PC)

## 2.4.5

### Added
- Live TV custom channels that play your downloaded library: random or latest movies, episodes, a mix, or one show in order
- The XMLTV guide lists the actual title on that channel (show, episode, or movie)

### Notes
- ffmpeg is required for these channels
- Includes `latest.yml` on the GitHub release for auto-update

## 2.4.4

### Changed
- Find / Get other torrent window no longer shows search notes (for example “Dropped N pre-air torrent(s)”). Those stay in the activity Log.
- GitHub README no longer shows the large logo above the description

## 2.4.3

### Added
- **TV episode air-date torrent filter**: Find and auto-hunt keep only torrents published on/after the episode air date when the upload date is known (UTC calendar day)
- `SearchResult.publishedAt` parsed from sources that expose it (RSS `pubDate`, API `added`/`created`/`date`/`PublishDate`, etc.); undated results are still shown
- Hunt skips episodes that have not aired yet (reinforces existing upcoming status skip)
- Activity log notes when pre-air torrents are dropped
- Settings hint: episode torrents before air date are ignored when the date is known

### Notes
- No VPN / OpenVPN / bind / split-tunnel changes
- Includes `latest.yml` on the GitHub release for auto-update


## 2.4.2

### Added
- **TV `.nfo` metadata** for Plex / Kodi local agents: writes `tvshow.nfo` in the show root and an episode `.nfo` beside each placed video (same basename as the `.mkv`/`.mp4`)
- `tvshow.nfo` is upserted on successful episode place, when a season folder is created for a download, on single-show refresh, and during refresh-all (folder scan import too)
- **Movies (nice-to-have):** `movie.nfo` plus basename `.nfo` beside the video on successful movie place
- Kodi-shaped XML with title/plot/premiered/year, `uniqueid` for IMDb + TVMaze (show id field), optional poster/fanart URLs
- Activity log: brief `NFO written:` lines per file on download complete; refresh-all reports `tvshow.nfo` count

### Notes
- Folder naming unchanged; VPN / workers unchanged
- Includes `latest.yml` on the GitHub release for auto-update


## 2.4.1

### Fixed
- **Refresh all → hunt UI freeze** on large libraries (300+ shows): library worker now **streams** finished shows in small batches instead of returning one giant structured-clone of every show tree
- Main **upserts with yields** between batches and **throttles `library:changed`** (~500ms) during bulk refresh, with one final emit at the end
- Hunt receives **compact hunt DTOs** (ids + candidate episodes only) — no second full-library postMessage clone
- Hunt verbose logs stay detailed but are **batched** to main (logBatch) so sync IPC does not flood the UI thread
- Library / App renderer **ignore or debounce** mid-refresh `library:changed` floods so poster grids are not fully re-rendered on every emit
- Bulk refresh persists the store every few shows instead of rewriting the entire library file after each upsert

### Notes
- No VPN / OpenVPN / bind / split-tunnel changes
- Includes `latest.yml` on the GitHub release for auto-update


## 2.4.0

### Added
- **Verbose hunt logging restored**: paused shows, ignored episodes, already-downloading, already-have / no-upgrade, status skips, each show scan line, pick reasons, and download starts all appear again in **See log**.
- Hunt worker **streams** log lines to the activity log while hunting (not only a summary at the end).
- **Log writer worker**: activity log file I/O runs on a dedicated worker with buffered async flushes so spam does not freeze the UI (falls back to main if the worker cannot start).
- **FTP worker**: finished-file uploads run off main.
- **Backup worker**: heavy JSON stringify/parse + read/write for export/import run off main.
- **Live TV worker**: lineup / M3U / Xtream / XMLTV fetch+parse run off main; HDHomeRun server stays on main.
- **Telegram send worker**: outbound notify/sendMessage/sendPhoto HTTP runs off main; bot receive/polling stays on main.

### Changed
- Hunt download kickoff still uses the torrent utility path; applying many intents yields between starts so the UI stays responsive.
- App update check/download remains on Electron main (`electron-updater` requires it); logging unchanged.
- VPN / OpenVPN / bind / split-tunnel connect logic **unchanged**; VPN status wiring stays on main.

### Notes
- Existing library / hunt / torrent-utility / search / metadata workers kept.
- Activity log notes worker vs main-fallback once per subsystem.

## 2.3.6

- **Fix**: Auto hunt after refresh no longer freezes the UI — decision/search/pick run on a dedicated `hunt-worker` (`worker_threads`), not Electron main yields
- Worker returns start-download intents only; main handles VPN/kill-switch gate, `downloadEngine.start` / `startMovie` (yielded), progress UI, and activity-log summaries
- Packaged `hunt-worker.js` via vite + `asarUnpack` (same pattern as library/search workers); falls back to main only if the worker fails to start (one log line)
- Same monitored / ignored / upgrade / tried-hash rules; Manual Find unchanged; WebTorrent stays in torrent-utility; no VPN changes
- Activity log: hunt uses worker vs fallback; routine skips summarized (no per-skip spam)

## 2.3.5

- **Fix**: Library **Refresh all** / hunt no longer freezes the UI — heavy TVMaze fetch + local episode indexing run on a dedicated `library-worker` (`worker_threads`), not Electron main or the GUI
- Main only orchestrates: start job, receive progress/results, upsert store, then auto-download/hunt (chunked with yields so Downloads/Settings stay clickable)
- Folder **Scan & import** preview + TV metadata fetch use the same worker; falls back to main only if the worker fails to start (one activity-log line, no spam)
- Packaged `library-worker.js` via vite + `asarUnpack` (same pattern as metadata/search workers)
- Monitored / ignored / upgrade rules unchanged; WebTorrent stays in `torrent-utility`; no VPN changes

## 2.3.4

- **Fix**: Full library **Refresh all** no longer freezes the UI on large libraries (300+ shows)
- Still runs on **Electron main** (not utilityProcess / search workers) — needs store, download engine, and VPN checks — but yields the event loop between every show and every movie hunt job so Settings / Downloads stay navigable
- `library:refreshAll` returns immediately and streams progress / done events; activity log records start + finish with duration and counts
- Movie upgrade hunt: stop INFO-spamming every “already have / no upgrade needed”; one summary line (e.g. skipped 9 already-have). Started downloads and real failures unchanged
- Monitored / ignored / upgrade rules unchanged; no VPN changes

## 2.3.3

- **Fix**: Episode **Ignored** now overrides everything — including when a file is already on disk or a download is active
- Status resolve priority: ignored → downloading → on-disk downloaded → other overrides → air-date
- Setting Ignored (episode or season) cancels any active download for that ep and remembers tried hashes; refresh keeps Ignored (not flipped back to Downloaded)
- Download complete no longer writes a `downloaded` override if the user already set Ignored
- Auto hunt / upgrade / try-next skip ignored (status or override); activity log notes when Ignored overrides a downloaded file or cancels a download
- Manual Find stays available; no VPN changes

## 2.3.2

- **Fix**: WebTorrent `utilityProcess` failed to start on packaged Windows builds because the unpacked entry could not `require()` WebTorrent's JS deps that live only inside `app.asar`
- Set `NODE_PATH` (and a Module.globalPaths bootstrap) so the download helper resolves `app.asar` + `app.asar.unpacked` node_modules
- **Floater / backup download worker**: still only one active WebTorrent utilityProcess; if it fails to become ready, exits, or crashes mid-session, automatically spawn a replacement with backoff (limited retries) and hand the queue to it
- Only fall back to the UI/main process if the floater also cannot start; toast: “Download worker unavailable — using UI process until restart” + concrete reason in **See log**
- Not a pool of idle download workers — search workers stay separate and unchanged
- No VPN / OpenVPN / bind / split-tunnel changes

## 2.3.1

- **Richer activity log**: See log now trails essentially every meaningful action with timestamps
- Auto hunt: which shows/movies are scanned, each episode/movie check, skip reasons (monitoring paused, ignored, already downloading, already have, below min seeders, tried hashes, no candidates)
- Torrent choice in plain words (title, short infoHash, resolution, seeders, preferred/upgrade/try-next, skipped tried hashes)
- Cancel/abandon always includes reason (user cancel, 1h stuck, exe/quality reject, replaced by next)
- Also: refresh/scan/import, episode/season status, backup, requests/Telegram, updater, FTP, Live TV, portal apply, download progress milestones (25/50/75%), restore-after-restart
- Still omits passwords, tokens, VPN credentials, and full magnet URIs (~7 day retention unchanged)
- No VPN/OpenVPN/bind/split-tunnel logic changes

## 2.3.0

- **Activity log**: Settings → Logging → **See log** opens an in-app viewer (not Notepad)
- Timestamped lines for app start/quit, settings saves, library add/remove/refresh, monitor pause/resume, search start/results, download start/pause/resume/cancel/complete/fail/stuck-abandon/try-next, Telegram approve/deny, toasts/errors, and VPN connect/disconnect status changes (no VPN logic changes)
- Daily log files under userData `logs/` with ~**7 day** auto-prune; secrets and full magnets omitted
- Viewer: scrollable dark UI, newest-at-bottom toggle, live refresh, Copy, Open folder

## 2.2.1

- **Downloads seeders**: show real connected seeder count from the torrent engine (no more confusing `0 / N L`); remove the Peers column
- **Health**: never mark DEAD while download speed is > 0; Health tracks seeders + transfer again
- **Tried / rejected torrents**: persist infohashes per episode/movie across restarts (cancel, exe/quality reject, stuck abandon) and skip them on the next auto-download / try-next search
- **Stuck 1 hour**: if an active download gains ~no bytes for 1 hour, abandon it, record as tried, and automatically start the next candidate

## 2.2.0

- **Per-show / per-movie monitoring**: on Show and Movie detail, toggle **Monitor for new episodes** / **Monitor for download**. When off (Paused), Nightfeed skips auto-download, upgrade hunting, and refresh snatch for that title only; global auto-download stays on for everything else. Manual Find / Get still works. Telegram approvals can still force a grab.
- **Library & Movies multi-select**: checkboxes on posters, select-all visible, clear selection, and a sticky bulk bar for pause/resume monitoring, status changes (TV: ignore/want missing episodes; Movies: missing/downloaded), and remove from library.


## 2.1.3

- VPN: fix false **handshake timed out** when OpenVPN was already up (Interactive Service)
- Treat `Initialization Sequence Completed` **or** `CONNECTED,SUCCESS` (log/mgmt) as connected; adopting a bind IP while connecting also promotes to connected
- Management: after auth send `state` (query) plus `state on` so late attach still sees CONNECTED; reconnect mgmt without treating `MANAGEMENT: Client disconnected` as VPN failure
- Soft wait (~25s) and hard timeout (~75s) re-scan `ovpn.log` / log buffer before Waiting… / failHandshake — never kill a tunnel that already reported success

## 2.1.2

- VPN: no code regression from 2.1.1 bind/kick — torrent `kickQueue` during OpenVPN handshake is now skipped / deduped so status spam cannot interfere
- VPN UX: stuck **Waiting for VPN handshake…** shows recent OpenVPN log lines + log path; hard-timeout (~75s) becomes an actionable **error** with Connect-to-retry
- Keep 2.1.1 queue/resume fixes


## 2.1.1

- Fix Downloads stuck on **Queued**: up to 3 torrents now start (**Downloading**) as soon as a slot is taken; the rest stay queued and promote when a slot frees
- Resume-after-restart applies engine settings and kicks the queue before/after restore so persisted items actually start
- Peer/seeder counts refresh while active (Health updates even at 0 B/s); waiting-in-queue no longer shows Health Dead


## 2.1.0

- **Minimum seeders** setting (default 8) for auto-download / best-torrent pick; picks below the threshold are skipped
- Downloads tab shows live **seeders**, peers, and a **Health** label (Excellent → Dead)
- Ranking: preferred resolution first, then higher seeders (Settings hint)
- Incomplete downloads **resume after restart / update** (persisted queue + WebTorrent path resume)
- Bulk **Scan folders & import**: past aired episodes without a local file are marked **ignored** (won’t snatch the back catalog); matched files stay downloaded; future/unaired unchanged
- Show detail opens the **latest season** by default
- **Per-show overrides** for preferred/minimum TV resolution and min file sizes (MB per 720/1080/2160); blank = use global
- **Upgrade hunting**: if an episode or movie was kept at minimum while preferred is higher, keep searching and queue preferred; old file replaced only after the upgrade passes quality checks
- Settings: remove “off by default” / AnimeTosho help wording from torrent & anime source UI


See [GitHub Releases](https://github.com/remie1529/Nightfeed/releases) for **2.0.0+** notes and installers.

## 2.0.3

- Episode Find / auto-download require torrent titles to match the show name (not just a shared franchise word + SxxExx)
- Soft-rank closer show-name matches first (fixes Monster anthology cross-hits)

## 2.0.2

- Remove leftover GitHub token field from Settings (Updates) — sorry it was still there after going public
- Updater uses public remie1529/Nightfeed Releases only (no token)

## 2.0.1

- Fix Find showing wrong episodes when no exact SxxExx match (no unfiltered fallback)
- Harden episode title matching against other SxxExx / NxNN tags


Older 1.x history was removed when Nightfeed went public with v2.0.0.