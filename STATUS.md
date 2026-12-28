# Nightfeed status

**Current:** v2.4.50 (Stable Electron) + v3.0.0-beta.1 (Pure Rust Beta) — Release channel switch in Settings and complete native Rust rewrite sharing the exact Electron settings & library store.

# Status v2.4.50 & v3.0.0-beta.1

## Added
- **Release channel** selector in Settings (`Stable (Electron)` ↔ `Beta (Native Rust rewrite)`) using GitHub `latest.yml` and `beta.yml`
- Pure-Rust Nightfeed Beta (`nightfeed-rs/`, ~5.1 MB NSIS installer) with full Electron settings & library store compatibility (`%APPDATA%\Nightfeed\torrent-data.json`), `librqbit` BitTorrent engine, OpenVPN split-tunnel + kill switch, Live TV HDHomeRun + XMLTV + GPU ffmpeg streaming, Telegram Bot, Web Request Portal, FTP upload, MCP server, and Addons overview

# Status v2.4.49

## Fixed
- Movie **Download best** and MCP auto-pick now enforce `minSizeMb`, minimum resolution, seeders, and junk filters before adding a torrent
- WebTorrent checks exact video file size and labeled resolution on `ready` (0% downloaded) to reject undersized torrents immediately instead of downloading them first

# Status v2.4.48

## Improved & Fixed
- Sized IMDb/Amazon poster URLs (`UX140` / `UX360` / `UX560`) cut movie poster downloads ~80x and eliminate heavy downscale aliasing/pixelation
- Viewport-aware `Poster` lazy-loading + skeleton shimmer, deduplicated & concurrency-capped `poster-cache.ts` with oversized-image downscaling, and crisp `140–168px` poster grid sizing

# Status v2.4.47

## Changed
- Switched repository and package license to MIT License

## Added & Fixed (Live TV)
- Verified GPU encoder probing (`h264_nvenc` / `h264_qsv` / `h264_amf` / `libx264`) + `vcopy-aac` + `hw-swdec` fallback + monotonic MPEG-TS timestamps
- Fixed “One show, in order” sorting, real `ffprobe` duration caching, continuous cross-midnight scheduling, and no dead-silence gaps
- Added shared channel stream fan-out with 2-second grace period, first-byte `200`/`502` ffmpeg handling, full custom headers, and HLS live-edge / AES-128 / fMP4 checks
- Added `.xml.gz` / gzipped XMLTV support, compressed disk EPG cache (`>8 MB` survives restarts), O(N) XMLTV indexing, and O(1)-readdir icon previews
- Upgraded Live TV UI with editable custom channels + Now playing, per-channel Test, Enabled-only filter, dismissible error banner, and source-flush before refresh

# Status v2.4.46

## Fixed
- Delayed startup update check from 4s to 15s, added automatic retries for transient network errors (`net::ERR_NETWORK_CHANGED`, disconnects, timeouts) in both update checks and downloads, deduplicated overlapping runs, and cleared stale background network errors from Settings

# Status v2.4.45

## Security
- Electron renderer `sandbox: true`, `http:`/`https:`-only external links, and `will-navigate` protection
- Web Portal hardened: XSS fix, URL/input caps, async `scrypt` login, rate limiting, CSRF tokens + origin checks, security headers/CSP, request isolation, and serialized restart/stop
- Safe Zip-Slip-checked extraction for addons and Live TV ffmpeg, stricter addon manifest/symlink/command isolation, no HTTPS→HTTP downgrade, and full Telegram/Jackett secret redaction

## Improved & Fixed
- Root Error Boundary, bounded poster cache without double-fetches, and broken-image fallback
- Live TV table pagination, O(N) bulk toggles, smooth channel-number editing, serialized saves, and preserved custom logo previews
- Cleaned up listener/timer leaks, debounced log reloads, stale-response guards across detail/calendar/trailer/downloads views, and UX polish in Addons, Movies, and Folder Scan Import

# Status v2.4.44

## Fixed
- Shared `SingleWorkerClient` across worker pools: crash rejection/respawn, no permanent fallback on normal errors, and full pool cleanup on quit
- Live TV streaming pacing/backpressure, async `ffprobe`, upstream cleanup on disconnect, crash-safe HTTP routes, redirect limits, and in-memory >8 MB XMLTV support
- MCP server tracks/closes open SSE streams on shutdown and hardens JSON-RPC / tool argument handling
- Search response-body timeouts, year-titled movie matching (Blade Runner 2049 / 1917), junk filtering, and manual-torrent title guessing
- Clean quit flushing for activity log and downloads, plus music-request poster and double-approve race fixes

# Status v2.4.43

## Fixed
- Backup export and import preserve Live TV channels, custom library channels, and episode resolutions, and re-sync services on restore
- Bulk show refresh merges into live library state without clobbering concurrent changes
- Loose movie files resolve independently during folder scans and local playback checks
- Settings disables Save before load, fixes folder-input focus loss, scopes Telegram test saves, and hardens numeric inputs
- Consolidated shared types, fixed TypeScript checks, and added automated unit tests (`npm test`, `npm run typecheck`)

# Status v2.4.42

## Changed
- Downloads → Add torrent looks up the title and year and adds the movie or show before the download starts

# Status v2.4.41

## Added
- Downloads → Add torrent matches the name to a library show or movie, moves the video when finished, and deletes the .torrent file

# Status v2.4.40

## Fixed
- Show search requires short numbers to be whole words, so 9-1-1 S10E01 does not return South Park S10E01

# Status v2.4.39

## Fixed
- Settings shows the MCP token instead of an empty box

# Status v2.4.38

## Fixed
- Startup no longer crashes looking for mcp-protocol.js

# Status v2.4.37

## Added
- MCP on 127.0.0.1 lets an agent list the library, add titles, and start downloads
- Settings has the switch, port, token, and a config to copy

# Status v2.4.36

## Changed
- Pressing Get and choosing a torrent ignores the minimum file size for that resolution

# Status v2.4.35

## Added
- Settings has “Link playlist as album” for Music
- Settings can clear the album on songs already in the music folder
- Addon settings support a checkbox and a button

# Status v2.4.34

## Added
- Music tab downloads songs and Spotify playlists into a folder chosen in Settings
- Music 1.1.0 installs yt-dlp and ffmpeg into app data when a download needs them
- Music 1.2.0 retries a song up to three times and converts a saved audio file to MP3 when the first pass stops short
- Music 1.3.0 skips songs already saved and replaces playlist artwork with the song cover, including songs already in the folder
- `/request-music` uses the Requests list. Admins use `/music playlist`
- Addons can define Settings fields and Telegram commands for request chats

# Status v2.4.33

## Added
- An addon can register an admin Telegram command with api.telegram.command
- Plex Media Server Control shows status, viewers, and start, stop, kill, restart, and open web

# Status v2.4.32

## Changed
- A soft reboot runs only when RAM stays above 2 GB and no download, refresh, hunt, or Live TV stream is active

# Status v2.4.31

## Fixed
- Refresh logs one line per show, not one line per episode
- The log screen reads the end of the file, so a large log does not freeze the app

# Status v2.4.30

## Changed
- An enabled addon runs in a separate background process
- The addon API is unchanged

# Status v2.4.29

## Fixed
- The download worker loads WebTorrent's dependencies in the installed app
- FTP upload worker can load basic-ftp from the installed app

# Status v2.4.28

## Changed
- Refresh checks for newer approved addons
- Installed list has Update on the row, and no longer opens the addon page from there

# Status v2.4.27

## Added
- Show and movie metadata screens load before the title is added
- Add on that screen keeps only unaired episodes for a series

# Status v2.4.26

## Fixed
- An addon tab shows the page content, including scripts and pictures

# Status v2.4.25

## Added
- Addon page buttons can talk to the addon
- Open a show or movie that is already in the library, then return to the addon tab

# Status v2.4.24

## Added
- Update appears when the approved addon version is newer
- That update replaces only the addon

# Status v2.4.23

## Fixed
- Library count and other addon pages appear in the left menu

# Status v2.4.22

## Added
- Addons store for approved addons
- Install from a file
- Addon manager to turn addons on, off, or remove them
- ADDONS.md

# Status v2.4.21

## Removed
- Upcoming tab and its premiere list

# Status v2.4.20

## Added
- TorrentFunk JSON search
- Torrentz RSS search

# Status v2.4.19

## Added
- Remove from TV show results
- Remove from movie results

## Fixed
- A parenthetical translation is no longer accepted just because it is glued to the film name

# Status v2.4.18

## Fixed
- Movie search drops other films that share a word, a year, or a made-up translation
- A date in the torrent name has to sit near this film's release date

# Status v2.4.17

## Fixed
- Movie search drops longer or different titles that only share a word with the film

# Status v2.4.16

## Fixed
- Movie search no longer lists other films that merely share the release year

# Status v2.4.15

## Added
- Trailer button on show and movie metadata
- Playback stays inside Nightfeed

# Status v2.4.11

## Added
- Search on the activity log

## Fixed
- Corner popups for torrent search failures are gone; the message is in the log
- Clearing a Live TV EPG id is remembered
- Taskbar and desktop shortcut use the Nightfeed logo

# Status v2.4.10

## Fixed
- Library channels are kept on playlist refresh and across updates
- Playback follows the guide slot instead of jumping to the next file early

# Status v2.4.9

## Changed
- Movie Find sorts by upload date, newest on top
- Titles that are not the movie’s release year are removed

# Status v2.4.8

## Changed
- H.264 library files are copied, not re-encoded
- Other codecs use GPU decode and encode

# Status v2.4.7

## Changed
- Library channels encode with h264_nvenc, h264_qsv, or h264_amf; CPU fallback if the GPU encoder will not start

# Status v2.4.6

## Changed
- First play of a library channel downloads ffmpeg into %AppData%\\Nightfeed\\ffmpeg

# Status v2.4.5

## New
- Create one or more Live TV channels: random/latest movies, episodes, mix, or one show
- EPG shows what is playing

# Status v2.4.4

## Changed
- Find / Get other no longer shows the red search banner
- README logo image removed

# Status v2.4.3

## New
- Episode Find + auto-hunt drop torrents uploaded before the episode air date (when `publishedAt` is known)
- Undated torrent results still allowed so sources without dates keep working
- Hunt reinforces skip of not-yet-aired episodes

## Unchanged
- VPN / OpenVPN / bind / split-tunnel
- Folder naming; NFO metadata from 2.4.2


# Nightfeed status

**Current:** v2.4.2 — TV (and movie) Kodi-compatible `.nfo` sidecars for Plex.

# Status v2.4.2

## New
- `tvshow.nfo` + episode `.nfo` written when TV episodes land in the library; upserted on refresh
- Optional `movie.nfo` / basename `.nfo` on movie finalize
- Activity log notes NFO writes

## Unchanged
- Folder naming scheme
- VPN / OpenVPN / bind / split-tunnel
- Workers (library / hunt / torrent-utility / etc.)


# Nightfeed status

**Current:** v2.4.1 — Refresh→hunt UI freeze fix (streamed upserts + slim hunt DTOs).

# Status v2.4.1

## Fixed
- Refresh all with 300+ shows no longer freezes when results hit main / hunt starts
- Library worker streams show batches; main yields between upserts; `library:changed` throttled
- Hunt worker gets slim DTOs; log lines batched; renderer ignores mid-refresh change floods

## Unchanged
- VPN connect / OpenVPN / bind / split-tunnel logic
- Verbose hunt log content (still detailed; delivery is async/batched)


# Nightfeed status

**Current:** v2.4.0 — Verbose hunt logs + more workers off main.

# Status v2.4.0

## Fixed
- Verbose per-item hunt activity lines visible again in See log (paused / ignored / already downloading / already-have / status / scan / pick / download start)
- UI stays responsive during refresh + hunt + FTP + backup thanks to dedicated workers + buffered log writes

## New
- Log writer, FTP, backup, Live TV refresh, and Telegram outbound send workers (packaged via vite + asarUnpack)
- Hunt worker streams log lines live to the activity log

## Unchanged
- VPN connect / OpenVPN / bind / split-tunnel logic; VPN status wiring on main
- Library / hunt / torrent-utility / search / metadata workers kept
- App updater stays on main (electron-updater)

## Nightfeed status

**Current:** v2.3.6 — Dedicated auto-hunt worker (UI stays responsive during hunt).

# Status v2.3.6

## Fixed
- Auto hunt / movie upgrade after Refresh all no longer freezes the window — work runs on `hunt-worker`, not main-process yields

## Changed
- Main only gates VPN, starts downloads from worker intents, and logs summaries; activity log notes worker vs fallback once

# Status v2.3.5

## Fixed
- Refresh all / folder scan no longer freeze the window on 300+ shows — work runs on `library-worker`, not main/`setTimeout(0)` yields

## Changed
- Main process only starts the job, applies results, and runs chunked hunt; activity log notes worker vs fallback once

# Status v2.3.4

## Fixed
- Full library refresh + movie upgrade hunt no longer freezes the UI on large libraries
- Activity log no longer INFO-logs every movie “already have” skip during upgrade hunt (summarized)

## Changed
- Refresh-all stays on Electron main (not a utilityProcess) but yields between jobs; IPC returns quickly with progress events

# Status v2.3.3

## Fixed
- Setting an episode to **Ignored** sticks after refresh even when the file is already on disk (status no longer flips back to Downloaded)
- Active downloads for that episode are cancelled; auto hunt / upgrade / try-next never touch ignored episodes
- Completing a download does not overwrite an Ignored override

# Status v2.3.2

## Fixed
- Packaged Windows: download `utilityProcess` can resolve WebTorrent deps from `app.asar` when the entry runs from `app.asar.unpacked`
- Activity log shows concrete failure (path / stderr / exit); toast no longer implies “need more workers”

## New
- Floater download worker: one active utilityProcess; auto-respawn with backoff on failure and hand off the queue; UI-process fallback only after floater budget is exhausted

# Status v2.3.1

## New
- Activity log covers auto hunt checks, torrent choice reasons, cancel/abandon reasons, and most app actions (library, search, downloads, Telegram, updater, backup, Live TV, portal)
- Skip reasons for ignored / not monitored / already downloading / below seeders / tried hashes / no candidates
- Progress milestones at 25/50/75%; ~7 day retention unchanged; no VPN logic changes

# Status v2.3.0

## New
- Settings **Logging** section with **See log** → dedicated in-app log viewer
- Central main-process logger (daily files under userData/logs, prune after ~one week)
- Mirrors downloads, searches, library/monitor changes, settings, Telegram approve/deny, errors; VPN status changes only (no VPN code changes)

# Status v2.2.1

## Fixed
- Seeders column shows real connected seeder count (removed confusing `0 / N L` and Peers column)
- Health no longer DEAD while downloading at speed

## New
- Durable tried/rejected infohashes per episode/movie (survive restart; skipped on auto-download / try-next)
- Active download with no byte progress for 1 hour is abandoned and the next candidate is started

# Status v2.0.3

## Fixed
- Find / auto-download no longer list other anthology shows that share a franchise word + SxxExx (e.g. Monster Ed Gein / Dahmer when searching Lizzie Borden)
- After episode-tag match, torrent titles must match distinctive show-name tokens; exact-ish show matches soft-rank first

# Status v2.0.2

## Fixed
- Settings Updates no longer shows a GitHub token field (left over after going public)
- Auto-updater always uses public remie1529/Nightfeed Releases with no token

# Status v2.0.1

## Fixed
- Find episode search no longer falls back to unfiltered torrent results when no title matches SxxExx
- Episode title matching rejects other SxxExx / NxNN tags; still rejects multi-episode / season packs

# Status v2.0.0

## New
- Settings: minimum file size for TV shows and for movies (per 720p / 1080p / 2160p); legacy shared mins migrate into both

# Status v1.9.5

## Fixed
- Crash-restart task registers for the current user without elevation when possible
- Settings fills maximized window width like Library

# Status v1.9.4

## New
- Settings accordion (Updates / Backup / About stay open)
- Poster grid fills maximized width

# Status v1.9.3

## New
- Do not reveal the main UI until startup work has finished

# Status v1.9.2

## New
- Loading screen on launch
- Settings: Restart Nightfeed if it crashes (Task Scheduler watchdog)

# Status v1.9.1

## New
- Icon previews use data URLs (CSP was blocking tuner HTTP)
- Icons saved as PNG and listed in XMLTV + lineup.json for Plex

# Status v1.9.0

## New
- Per-channel custom icon and XMLTV EPG id
- Fake repeating EPG (per channel or auto when missing)

# Status v1.8.9

## New
- Convert IPTV HLS to MPEG-TS for Plex; VLC M3U headers; stream errors in the Live TV tab

# Status v1.8.8

## New
- IPTV → Plex HDHomeRun tuner (M3U / Xtream / direct), channel picker, tuners, buffer
- WebTorrent no longer recreates the client on VPN ifIndex-only updates; fewer peers / slower UI ticks

# Status v1.8.7

## New
- Calendar tab: Monday–Sunday week of episode air dates
- Library **Missing episodes** filter

# Status v1.8.6

## New
- OpenVPN TAP log was parsed as `10.x.x.0` (network); torrents now bind `10.x.x.228` (host)

# Status v1.8.5

## New
- Windows torrent TCP uses IP_UNICAST_IF on the OpenVPN TAP index so seeders are reachable without a full-tunnel default route

# Status v1.8.4

## New
- High-metric TUN default plus Windows strong-host on the LAN so torrent sockets bound to the VPN actually leave through the tunnel
- One-time Administrator prompt (scheduled task) so this routing survives later Connects
- OpenVPN log: `%AppData%\Nightfeed\vpn\ovpn.log`

# Status v1.8.3

## New
- Long torrent titles wrap in the Find window
- Res, Size, Seeds, and Download stay on one line (no clipped columns)

# Status v1.8.2

## New
- Split tunnel again: `route-nopull`, ignore `redirect-gateway` def1, high-metric TUN default
- Strip full-tunnel lines from the imported .ovpn so the VPN cannot steal the PC default route
- Torrent sockets bind to the VPN IP; whatismyipaddress.com / Plex should show the ISP IP
- Disconnect + reconnect OpenVPN after installing

# Status v1.8.1

## New
- In-app updates use a full installer download (no .blockmap hang)
- Progress percent, Retry download, Restart & install when the file is actually ready
