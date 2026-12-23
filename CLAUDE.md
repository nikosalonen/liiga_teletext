# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Project Overview

Rust terminal application displaying Finnish Hockey League (Liiga) results in authentic YLE Teksti-TV (teletext) style. Features real-time data fetching from the Liiga API, multi-level caching, interactive page navigation, and multiple display modes.

- **Rust Edition**: 2024, MSRV 1.93.1 (let chains need 1.88; the `serial_test` 4 dev-dependency needs 1.93.1). Keep `rust-version` in Cargo.toml, the README, and the CI `msrv` job in sync; only bump when code actually needs a newer feature
- **Async Runtime**: Tokio (full features)
- **Terminal**: Crossterm for cross-platform raw mode / alternate screen

## Development Commands

```bash
# Build
cargo build --release

# Run tests (MUST pass before any commit)
cargo test --all-features

# Run a single test by name
cargo test test_name_here

# Run tests in a specific module
cargo test --all-features -- module_name::

# Clippy (MUST pass with zero warnings before any commit)
cargo clippy --all-features --all-targets -- -D warnings

# Format (MUST run before any commit)
cargo fmt

# Run the app
cargo run --release                          # Interactive mode (default)
cargo run --release -- --once                # One-shot display, exit immediately
cargo run --release -- --date 2025-01-15     # Specific date
cargo run --release -- --compact             # Compact multi-column layout
cargo run --release -- --wide                # Wide two-column (128+ chars terminal)
```

## Code Architecture

### Data Flow

```
main.rs (CLI parsing via clap)
  → commands.rs (dispatch: --once, --version, config ops)
  → app.rs (interactive mode: RAII terminal setup, enters ui::run_interactive_ui)

Data Fetching:
  data_fetcher/api/orchestrator.rs::fetch_liiga_data()
    → determine date → build tournament list → fetch from Liiga API
    → data_fetcher/processors/ (game status, goal events, player names)
    → Returns Vec<GameData> + date string

Rendering:
  teletext_ui/ (TeletextPage: paginated content, buffered rendering)
  ui/interactive/ (event loop: state management, refresh coordination, input handling)
```

### Module Responsibilities

- **`cli.rs`** — Clap `Args` struct with all CLI flags
- **`commands.rs`** — Command handlers for non-interactive modes
- **`app.rs`** — Terminal setup (raw mode, alternate screen) with RAII cleanup
- **`data_fetcher/api/`** — HTTP client, API orchestration, URL building, date/season logic, bracket API
- **`data_fetcher/models/`** — API response types (`GameData`, `ScheduleResponse`, `DetailedGameResponse`, `StandingsResponse`, `BracketResponse`)
- **`data_fetcher/game_utils.rs`** — Game state utilities and helper functions
- **`data_fetcher/processors/`** — Game status determination, goal processing, player name fetching
- **`data_fetcher/cache/`** — Multi-level TTL caching (HTTP responses, tournaments, games, goals, players) and persistent disk-backed player name store
- **`data_fetcher/player_names/`** — Name formatting and disambiguation (e.g., "Saarela #7")
- **`teletext_ui/`** — Teletext page structure, rendering pipeline, pagination, display modes, standings display, bracket display, season utils
- **`teletext_ui/layout/`** — Column layout management, ANSI cache, layout config. Frames are made black by `ansi::on_black`, so new drawing code needs no background of its own. `TeletextPage::on_page_background` skips that when the user turned the background off: `main` passes the setting to `set_black_background` once, and every page picks it up in `TeletextPage::new`
- **`ui/interactive/`** — Interactive event loop: state management, navigation, refresh coordination, input handling, change detection, standings/series display
- **`schemas/`** — JSON schemas for API responses (game schedule, game details)
- **`ui/components/`** — Team abbreviations
- **`ui/teletext/`** — Colors, game result display, loading indicators, page config
- **`config/`** — TOML config with platform-specific paths, validation, user prompts
- **`error.rs`** — `AppError` enum via thiserror (API, network, config, validation errors)
- **`constants.rs`** — Cache TTLs, polling intervals, timeouts
- **`logging.rs`** — Tracing setup with daily rolling file appender
- **`version.rs`** — Crates.io version check
- **`self_update.rs`** — `--update`. Downloads `liiga_teletext-<target>` and its `.sha256` from the GitHub release for the crates.io latest version, verifies it, and swaps it in (Unix: `std::fs::rename` onto the canonicalized exe, because self-replace 1.5 follows only one symlink level; Windows: `self-replace`). No asset for the platform, a 404, or a network failure falls back to `cargo install`, but only when the running binary (symlinks resolved) is `liiga_teletext` directly in cargo's bin folder, `cargo` is on PATH, and never on Windows. An HTTP error status from GitHub (403, 429, 5xx), a checksum mismatch, a bad checksum file or a disk error stops the update and never falls back (`unavailable_or_error`). When the update can't finish, the error suggests `cargo install` only to cargo installs; everyone else gets the release page link. `run_update` is a thin wrapper around `Updater`, which tests point at wiremock and a fake `Cargo`
- **`local_time.rs`** — The current time and date in the user's zone (`zone`, `now`, `today`). Use these, **not** `ZonedDateTime::now()` or `TimeZone::system()`: `jiff` goes straight to UTC when `TZ` can't be read (`TZ=helsinki`), while `zone` falls back to the machine's zone first. `TZ` is ignored on Windows. `jiff`'s `tzdb-bundle-always` feature puts a copy of the time zone database in the binary (about 260 KB) for systems without `/usr/share/zoneinfo`; the system's copy comes first
- **`timezone_check.rs`** — Startup check that game times aren't in the wrong zone by mistake, which would shift every one of them with no visible error. Reports a `TZ` that forces UTC on a machine set to another zone, a `TZ` that can't be read (every time, not only when the machine is on UTC, and naming the zone used instead), and a machine zone that can't be read. Compares against `TimeZone::try_system_with_tz_env(None)`, which looks past `TZ`, because `jiff` obeys `TZ` and so sees nothing wrong with the `TZ=UTC` override. A copied `/etc/localtime` has no zone name, so messages give its offset; a missing one counts as UTC. Stays quiet for genuine UTC+00:00 zones (Europe/London in winter), named by the machine or by `TZ`: `is_utc` goes by the zone's name, and counts a zone without one, such as the rule `UTC0`, only if it is at UTC+00:00 now and never changes again
- **`pages/play.html`** — Goal video player on GitHub Pages, deployed by `pages.yml` on pushes to main that touch `pages/`. Liiga's clips are HLS (`playlist.m3u8`), which Firefox downloads instead of playing; the page plays them with hls.js (pinned version with an SRI hash), or with the browser's own HLS support. `game_display.rs::video_link_url` links `https://videos.liiga.fi/` clips as `play.html#<clip URL>`; other URLs stay raw, because the page only accepts `videos.liiga.fi` clips. The app links to the deployed page, so a page change goes live on merge, not on release

### Interactive Mode Event Loop (`ui/interactive/core.rs`)

```
loop {
  1. Check if auto-refresh needed (RefreshCoordinator)
  2. Fetch data if refresh requested → update state
  3. Render page if state changed (buffered output)
  4. Process keyboard events (←/→ pages, Shift+←/→ dates, 's' standings, 'p' bracket (playoffs only), 'k' calendar, 'l' live mode, 't' today, 'r' refresh, 'q' quit, digits for teletext page entry: 221 games / 222 standings / 223 bracket / 224 calendar, others show a "SIVUA EI LÖYDY" page over the current view, and that view's own number brings its page back)
  5. Sleep 50ms
}
```

Auto-refresh intervals: 15 seconds during live games, 30 seconds from 5 min before a scheduled start until the game starts, for at most 60 min after the start (same window as the schedule cache, `cache/mod.rs::is_awaiting_start`), 60 seconds otherwise (completed games served from 1-hour cache). A failed refresh keeps the last good games on screen with an error warning and is retried with backoff (2 → 4 → 8 → 10s), even when those games are all scheduled for later or the date is historical. Retries wait only for the backoff, not for the intervals above, but never less than a `--min-refresh-interval` the user has set (`refresh_manager.rs::retry_wait`). With nothing on screen yet (or only the loading screen), a failed fetch shows an error page instead; a failed fetch never brings a loading page. The standings and bracket pages behave the same way: a failed auto-refresh keeps the page with the warning (`refresh_coordinator.rs::finish_page_refresh`), and only a failed first load shows an error page. `fetch_day_data` and `fetch_tournament_games` treat a failed `runkosarja` fetch, or a day where nothing answered, as an error rather than "no games". So does `determine_active_tournaments` for a failure of any tournament, and `fetch_historical_games` for a past date. When other tournaments do have games on the date, the fetch succeeds with `DayGames::complete == false` instead. The app then shows the games it got with the footer warning and keeps retrying, unless a game on screen is missing: that counts as a failed refresh, so no game disappears (`refresh_coordinator.rs::lacks_games_on_screen`). `--once` shows them, warns on stderr and exits with 1. A next game date whose games can't be fetched gives an incomplete day without games for the date that was asked for. The number of live games doesn't change the interval; only `--min-refresh-interval` does. Unchanged data brings no new page, so a refresh must build one anyway when the screen shows something else: `refresh_coordinator.rs::screen_lacks_games` (games) and `page_outcome` (standings, bracket, calendar) decide that. Polling rate adapts to idle time (50ms → 200ms → 500ms).

### Caching Strategy

**In-memory TTL cache** — varies by game state. `cache/mod.rs::schedule_cache_ttl` picks the TTL of a day's schedule for both the HTTP response cache and the parsed tournament cache:
- Live games: 15s
- Starting soon: 30s, from 5 minutes before a game's scheduled start until the API marks it started, for at most 60 minutes after the scheduled start (covers late puck drops; a postponed game drops back to the normal TTL)
- Otherwise: 1 hour for parsed tournament, detailed game and goal event data; raw HTTP responses by endpoint (15s standings, 5 min `/games/`, 30 min `/schedule`, 10 min other). A schedule entry written before a game's 5-minute window is cut short so it expires when the window opens — the TTL is fixed at write time, so without this cap an entry fetched at T-6 min would hide the puck drop
- Player data: never expires (LRU eviction only)

**Persistent player name cache** (`data_fetcher/cache/persistence.rs`) — disk-backed JSON store keyed by team per season, so completed games skip the detailed game API endpoint on restart. Uses atomic write (tmp + rename), a sequence counter for dirty tracking, and season-scoped files (`players_{season}.json`) carrying a `version` field (current: 2 — files of any other version are discarded and rebuilt).

Stores **raw** `{first, last}` names, never pre-formatted ones. Disambiguation is applied per team in `get_players` on every read, because the set of players sharing a surname grows as the season accumulates rosters — baking a display name in at write time froze it against whichever game first cached that player, so the same finished game could render "Koivu" one day and "Koivu M." the next. Every game, live or finished, resolves scorers through this one store (`game_api.rs::goal_events_from_roster`), so both states share a single disambiguation scope; `create_goal_events_with_rosters` is only the fallback for when a team ID is missing.

**Tournament negative cache** (`data_fetcher/api/tournament_logic.rs`) — secondary tournament endpoints (e.g. unannounced `valmistavat_ottelut`) that fail with 502/503/404 are skipped for 15 minutes, with a reduced retry budget (1 instead of 3). `runkosarja` is exempt and always re-checked, and so is every tournament that has answered since the app started (`ANSWERED_TOURNAMENTS`): its failure is an outage, not an unpublished endpoint, and skipping it would hide live playoff games. A tournament that has never answered counts as unpublished only on 502, 503, "not found" or 403 (`means_no_games`); any other error is an outage. All attempts of a secondary tournament together get at most the HTTP timeout, so a slow outage doesn't use up the interactive fetch's time limit and lose the games the other tournaments returned.

**Playoff bracket visibility** (`data_fetcher/api/bracket_api.rs`) — the bracket (`p` / page 223) is hidden once every playoff game concluded more than 14 days ago (`LIIGA_BRACKET_GRACE_DAYS` overrides). `refresh_coordinator.rs::BracketCheck` finds out in the background at startup whether there is a bracket, and asks again every 60 seconds until the API answers. The bracket renders as a full side-by-side path with connectors on terminals ≥ ~80x24 (`teletext_ui/bracket_display.rs::render_full_path`), falling back to sequential tree and stacked layouts on smaller terminals. The layout is chosen when the page is built, so a resize rebuilds the page from the bracket stored in `ChangeDetectionState` (`state_manager.rs::rebuild_bracket_page`) instead of refetching. A failed bracket refresh keeps the bracket on screen with the footer warning; only a playoffs schedule that isn't published yet (404) counts as "no bracket".

**Calendar** (`k` / page 224, `data_fetcher/api/calendar_api.rs`, `teletext_ui/calendar_display.rs`) — a month grid plus the selected day's games, built from one season schedule request per tournament (`SeasonCalendar`, by local date). Seasons split at July (`models/calendar.rs::season_for_date`), so August practice games sit with the season they open. Cursor keys (arrows, Shift+arrows, `t`) only move `NavigationState::calendar_cursor`; `InteractiveState::show_calendar_at_cursor` redraws from the stored season and fetches only when the cursor leaves it (opening the calendar and auto-refresh still refetch the season). When a tournament other than `runkosarja` fails, the season comes back incomplete (`SeasonCalendarFetch::complete`): it never replaces a calendar of that season on screen, a first load shows it with the footer warning, and both retry. The page is laid out for the terminal size so it fits one screen (←/→ move the cursor, so it can't paginate; when even the month without blank rows is too tall, `compact_month` shows the weeks around the selected day) and is rebuilt on resize: the day's games sit beside the month when the content width is at least `GRID_WIDTH + COLUMN_GAP + LIST_WIDTH` (69, a 71-column terminal) and under it otherwise, and weeks and games get blank rows between them when the height allows. Leaving the calendar for the date already on screen goes through `preserved_games_page`, because a fetch of unchanged games brings no new page and would leave the calendar up. That rebuild uses `last_games` only when they are that date's games (`ChangeDetectionState::has_games_of`): a failed fetch for a picked day leaves the previous day's games there. `fetch_historical_games` also splits seasons at July, so a past August day finds its practice games.

### Configuration

Only `Config::load` asks for the API domain on a first run. Code that can do without a config (logging setup, the season countdown, the bracket check) uses `Config::load_if_configured`, which returns `None` instead. `normalize_api_domain` gives the form a new domain is tested and saved in (`https://`, no slash at the end). Saving writes the domain as it is, so commands that change another setting (`--set-log-file`, `--set-black-background`) never change an address already in the file.

TOML config at platform-specific paths (Linux: `~/.config/liiga_teletext/`, macOS: `~/Library/Application Support/liiga_teletext/`, Windows: `%APPDATA%\liiga_teletext/`).

Environment variable overrides: `LIIGA_API_DOMAIN`, `LIIGA_LOG_FILE`, `LIIGA_HTTP_TIMEOUT`, `LIIGA_BLACK_BACKGROUND` (`on`/`off`, default on; `black_background` in the config file, saved with `--set-black-background`), `LIIGA_BRACKET_GRACE_DAYS` (extends playoff bracket visibility, e.g. `400` to view last season's bracket in the off-season).

### Releases

Pushing a `vX.Y.Z` tag runs `release-binaries.yml` (publishing a release in the GitHub UI creates the tag). It builds the 4 prebuilt targets (no Intel Mac binary; the Apple Silicon one is built on an Intel machine, because GitHub runs short of Apple Silicon ones), attaches them with `.sha256` files to the GitHub release (creating the release if it doesn't exist yet), and only then publishes to crates.io. Keep that order: `--update` learns about new versions from crates.io, so publishing first means a 404 for the binary until the builds finish. Asset names must match `self_update.rs::asset_name_for`. `release-binaries.yml` also runs as a build-only dry run on PRs that touch it or `Cargo.lock`, except Dependabot's cargo PRs. To check all targets before a release, run it by hand: `gh workflow run release-binaries.yml`, with `--ref <branch>` to check a PR. Never pass a version tag as the ref: that publishes a real release.

## Critical Requirements

### Before Any Commit

1. `cargo test --all-features` — must pass
2. `cargo clippy --all-features --all-targets -- -D warnings` — zero warnings
3. `cargo fmt` — must be formatted

### Common Clippy Issues to Avoid

- `await_holding_lock`: Use `tokio::sync::Mutex` instead of `std::sync::Mutex` in async code
- `uninlined_format_args`: Use `format!("{var}")` not `format!("{}", var)`
- `needless_return`: Omit explicit `return` on last expression
- `unused_mut`: Remove unnecessary `mut` keywords

### Testing Conventions

- `#[tokio::test]` for async tests
- `wiremock` for HTTP mocking, `tempfile` for file ops
- `TestDataBuilder` in `testing_utils.rs` for mock game data
- Integration tests in `tests/` directory
- Time zone behavior (summer time days, midnight, the noon cutoff) in `tests/local_time_tests.rs`: `in_zone` runs a test again in a process with `TZ` set, because the app always uses the system zone

## Code exploration

If the tokensave MCP tools are available, use them to explore the code before reading files: `tokensave_context` for a question in plain English, `tokensave_search` for a symbol by name, and `tokensave_callers` or `tokensave_impact` to see what a change affects.
