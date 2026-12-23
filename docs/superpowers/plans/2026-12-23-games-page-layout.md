# Games Page Layout Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Make page 221 readable on every terminal theme, with scores next to the teams and wide mode lined up.

**Architecture:** One helper turns a finished frame black, called only where frames are built. The layout calculator gives the score its own column right after the widest away scorer line, and the live clock a column after that. Wide mode uses the same idea with fixed 21-column team boxes.

**Tech Stack:** Rust 2024, crossterm, existing `src/teletext_ui` modules. No new dependencies.

**Spec:** `docs/superpowers/specs/2026-12-23-games-page-layout-design.md`

## Global Constraints

- Background is color 16. No new colors. (A setting to turn the background off was added later; see the spec.)
- No extra rows per game. Goal types (`YV`, `IM`, ...) are never cut.
- Page width in `--once`: 80 columns, or 136 with `--wide`.
- Before every commit: `cargo fmt`, `cargo clippy --all-features --all-targets -- -D warnings`, `cargo test --all-features`.
- Work on a branch, not on `main`.

## Review Focus

1. A live overtime game (`3-2 ja`) on a 60-column terminal: score and clock must not touch. (Task 2)
2. A spinner tick on a light theme: its cells must stay black too. (Task 1)
3. A live playoff game in wide mode: series dots, score and clock must fit in 60 columns. (Task 3)
4. `--once` in a terminal narrower than 80 columns: the black block must not wrap or scroll the page. (Task 1)
5. A goal with three types and a long name in wide mode: the types stay whole and the away column stays put. (Task 3)

## Files

| File | Change |
|---|---|
| `src/teletext_ui/layout/ansi.rs` | `on_black`, `black_block`; `game_line_at` uses the renamed column |
| `src/teletext_ui/core.rs` | `build_frame` split out of `render_buffered` |
| `src/teletext_ui/indicators.rs` | animation frame goes through `on_black` |
| `src/teletext_ui/footer.rs` | drop the unused `_stdout` parameter |
| `src/teletext_ui/layout/config.rs`, `layout/mod.rs` | column rename and new column math |
| `src/teletext_ui/game_display.rs` | live game line, goal type boundary |
| `src/teletext_ui/rendering.rs` | wide mode lines |
| `src/teletext_ui/standings_display.rs` | blue playoff line |
| `src/testing_utils.rs` | `screen_rows`, `column_of` |
| `CLAUDE.md` | one line about `on_black` |

---

### Task 1: Black background

**Files:**
- Modify: `src/teletext_ui/layout/ansi.rs`, `src/teletext_ui/core.rs:400-610`, `src/teletext_ui/indicators.rs:51`, `src/teletext_ui/footer.rs:153`, `CLAUDE.md`
- Test: the `tests` modules in `ansi.rs` and `core.rs`

**Interfaces:**
- Produces: `ansi::on_black(text: &str) -> String`, `ansi::black_block(rows: usize, width: u16) -> String`, `TeletextPage::build_frame(&self, width: u16) -> Result<String, AppError>` (`pub(super)`)

- [ ] **Step 1: Write the failing tests**

In `ansi.rs`:

```rust
#[test]
fn test_on_black_sets_black_again_after_every_reset() {
    assert_eq!(
        on_black("\x1b[38;5;46m3-2\x1b[0m rl"),
        "\x1b[48;5;16m\x1b[38;5;46m3-2\x1b[0m\x1b[48;5;16m rl\x1b[0m"
    );
    // The event loop skips empty animation frames
    assert_eq!(on_black(""), "");
}

#[test]
fn test_black_block_erases_cells_instead_of_printing_spaces() {
    // Printed spaces would wrap in a terminal narrower than the page
    assert_eq!(black_block(2, 80), "\x1b[1;1H\x1b[80X\x1b[2;1H\x1b[80X");
}
```

In `core.rs`:

```rust
fn assert_all_black(frame: &str) {
    let body = frame.strip_suffix("\x1b[0m").expect("frame must end with a plain reset");
    assert!(body.starts_with("\x1b[48;5;16m"));
    assert_eq!(
        body.matches("\x1b[0m").count(),
        body.matches("\x1b[0m\x1b[48;5;16m").count()
    );
}

#[test]
fn test_interactive_frame_is_all_black() {
    // Page: height 24, width 80, footer on, one scheduled game
    let frame = page.build_frame(80).unwrap();
    assert_all_black(&frame);
    // The clear fills the screen with the background set before it
    assert!(frame.starts_with("\x1b[48;5;16m\x1b[H\x1b[0J"));
}

#[test]
fn test_animation_frame_is_all_black() {
    // Page: height 20, show_auto_refresh_indicator()
    assert_all_black(&page.build_animation_frame(80, 20));
}

#[test]
fn test_once_frame_paints_a_block_down_to_the_footer() {
    // Page: ignore_height_limit, footer on, one scheduled game.
    // Game on row 4, footer on row 7.
    let frame = page.build_frame(80).unwrap();
    assert_all_black(&frame);
    assert!(frame.contains("\x1b[7;1H\x1b[80X"));
    assert!(!frame.contains("\x1b[8;1H\x1b[80X"));
    assert!(!frame.contains("\x1b[0J"));
}
```

- [ ] **Step 2: Run them and see them fail**

Run: `cargo test --all-features black`
Expected: compile errors, `on_black`, `black_block` and `build_frame` not found.

- [ ] **Step 3: Implement**

- `on_black`: empty in, empty out. Otherwise put `\x1b[48;5;16m` first, replace each `\x1b[0m` with `\x1b[0m\x1b[48;5;16m`, and end with `\x1b[0m`.
- `black_block`: for rows 1 to `rows`, move to column 1 and erase `width` cells (`\x1b[{width}X`).
- Move everything in `render_buffered` between getting the width and `execute!(stdout, Print(buffer))` into `build_frame`. `render_buffered` keeps the cursor hide and show, the printing and the flush.
- With `ignore_height_limit`, `build_frame` puts `black_block(rows, width)` before the content. `rows` is `footer_y + 1` with a footer, otherwise `current_line - 1`, the last drawn row.
- `build_frame` and `build_animation_frame` return `on_black(&buffer)`.
- Remove `_stdout` from `render_footer_with_view` and its callers.
- In `CLAUDE.md`, add to the `teletext_ui/layout/` line: frames are made black by `ansi::on_black`, so new drawing code needs no background of its own.

- [ ] **Step 4: Run the tests**

Run: `cargo test --all-features`
Expected: PASS

- [ ] **Step 5: Look at it**

Run `cargo run --release -- --once --date 2026-12-19` in a light terminal theme.
Expected: a black 80-column block with white team names, and a shell prompt in its own colors below it.

- [ ] **Step 6: Commit**

`git commit -m "fix: draw every page on a black background"`

---

### Task 2: One score column next to the teams

**Files:**
- Modify: `src/teletext_ui/layout/config.rs`, `src/teletext_ui/layout/mod.rs:140-196`, `src/teletext_ui/layout/ansi.rs:62`, `src/teletext_ui/game_display.rs:310-372,672-680,775-778`, `src/testing_utils.rs`
- Test: `game_display.rs`, `layout/mod.rs`, `tests/game_display_integration_tests.rs`, `tests/comprehensive_end_to_end_tests.rs`

**Interfaces:**
- Produces: `LayoutConfig.score_column` (score or start time) and `LayoutConfig.clock_column` (live clock)
- Produces: `testing_utils::screen_rows(rendered: &str) -> Vec<String>` and `testing_utils::column_of(row: &str, text: &str) -> Option<usize>`

- [ ] **Step 1: Rename the columns, with no change in behavior**

In `src` and `tests`, first rename `score_column` to `clock_column`, then `time_column` to `score_column`. Finished scores are already drawn at the old `time_column`, so the new names say what the columns hold. Update the field comments and assertion messages.

Run: `cargo test --all-features`
Expected: PASS

- [ ] **Step 2: Add the test helpers**

- `screen_rows` replays `\x1b[row;colH` moves and `\n` onto a grid, skips colors and links, and returns the rows as text. Index 0 is row 1.
- `column_of` returns the 1-based character column where `text` starts.

- [ ] **Step 3: Write the failing tests** in `game_display.rs`

Use a local helper `render_at(games: &[GameData], width: u16) -> Vec<String>`. It builds an interactive page with `set_terminal_width(width)` and a tall screen, calls `render_normal_mode_content`, and returns `screen_rows`.

```rust
#[test]
fn test_live_finished_and_scheduled_games_share_the_score_column() {
    // Finished "2-3" with a 12-letter away scorer and goal types ["AV", "TM"],
    // live "1-3" with played_time 1872, scheduled "17.00"
    assert_eq!(column_of(finished_row, "2-3"), Some(51));
    assert_eq!(column_of(live_row, "1-3"), Some(51));
    assert_eq!(column_of(live_row, "31:12"), Some(59));
    assert_eq!(column_of(scheduled_row, "17.00"), Some(51));
}

#[test]
fn test_score_column_leaves_room_for_long_team_names() {
    // Scheduled games only
    assert_eq!(column_of(scheduled_row, "17.00"), Some(49));
}

#[test]
fn test_clock_and_goal_types_fit_with_the_longest_content() {
    // Live game, 20-letter away scorer, goal types ["YV", "AV", "TM"]
    for width in [70, 77, 80, 120] {
        assert!(live_row.trim_end().ends_with("31:12"));
        assert!(live_row.trim_end().chars().count() <= width as usize);
        let types = column_of(goal_row, "YV AV TM").expect("goal types cut");
        assert!(types + 8 < column_of(live_row, "1-3").unwrap());
    }
}

#[test]
fn test_live_overtime_score_and_clock_do_not_touch_on_narrow_screens() {
    // Live game, is_overtime, "3-2", played_time 3730
    for width in [50, 60, 69] {
        assert!(live_row.contains("3-2 ja "));
        assert!(live_row.trim_end().ends_with("62:10"));
        assert!(live_row.trim_end().chars().count() <= width as usize);
    }
}
```

Run: `cargo test --all-features game_display`
Expected: the new tests FAIL.

- [ ] **Step 4: Implement**

- `calculate_layout`, 70 columns and up, replaces both branches on `available_dynamic_width`:

```rust
let away_start = self.content_margin + 1 + config.home_team_width + config.separator_width;
// minute (2), space, name, play icon, space, goal types, then one empty column
let after_scorers =
    away_start + 3 + config.max_player_name_width + 2 + config.max_goal_types_width + 1;
let after_team_name = away_start + config.away_team_width + 1;
config.score_column = after_scorers
    .max(after_team_name)
    .min(self.terminal_width.saturating_sub(13));
config.clock_column = config.score_column + 8;
```

- `LayoutConfig::default()`: `score_column` 51, `clock_column` 59.
- `create_fallback_layout` keeps its positions, but `clock_column` is at most `terminal_width - 4`. The clock is wider than the score that used to be there.
- Live game line: draw the score at `score_column.min(clock_column.saturating_sub(score_length + 1))` and the clock at `clock_column`.
- Away goal type boundary: `score_column - 1` instead of `- 2`. Otherwise the longest goal type is moved left for no reason.

- [ ] **Step 5: Update tests that expect the old columns**

- `test_layout_config_default`: 51 and 59.
- `game_display_integration_tests.rs`, the check for `> 60` at 136 columns: `score_column >= 49`.

Run: `cargo test --all-features`
Expected: PASS

- [ ] **Step 6: Commit**

`git commit -m "fix: put scores next to the teams and in one column"`

---

### Task 3: Wide mode lines up

**Files:**
- Modify: `src/teletext_ui/layout/mod.rs:220-347`, `src/teletext_ui/rendering.rs:221-455`
- Test: `rendering.rs`, `layout/mod.rs`, `tests/game_display_integration_tests.rs`

**Interfaces:**
- Consumes: `score_column`, `clock_column`, `screen_rows`, `column_of` from Task 2
- Produces: nothing new

Columns inside a 60-column half: home 1-21, separator 22-24, away 25-45, score 47-53, clock 55-59.

- [ ] **Step 1: Write the failing tests** in `rendering.rs`

Local helper `wide_lines(game: &GameData) -> Vec<String>`: `calculate_wide_mode_layout` for a 60-column half, `format_game_for_wide_column`, then `screen_rows`.

```rust
#[test]
fn test_wide_scorers_start_under_their_team_names() {
    // KalPa - Tappara 2-3, home goal in minute 21, away goal in minute 29
    assert_eq!(column_of(&lines[0], "KalPa"), Some(1));
    assert_eq!(column_of(&lines[1], "21"), Some(1));
    assert_eq!(column_of(&lines[0], "Tappara"), Some(25));
    assert_eq!(column_of(&lines[1], "29"), Some(25));
    assert_eq!(column_of(&lines[0], "2-3"), Some(47));
}

#[test]
fn test_wide_goal_types_stay_whole_next_to_long_names() {
    // Home and away goals: 20-letter name, types ["YV", "AV", "TM"], away in minute 29
    assert_eq!(lines[1].matches("YV AV TM").count(), 2);
    assert_eq!(column_of(&lines[1], "29"), Some(25));
}

#[test]
fn test_wide_live_playoff_game_fits_its_half() {
    // Live, 2-1, played_time 1872, series 2-1, req_wins 4
    assert!(lines[0].starts_with("KalPa ●●○○"));
    assert_eq!(column_of(&lines[0], "Tappara ●○○○"), Some(25));
    assert_eq!(column_of(&lines[0], "31:12"), Some(55));
    assert!(lines[0].trim_end().chars().count() <= 60);
}
```

Run: `cargo test --all-features wide_`
Expected: the new tests FAIL.

- [ ] **Step 2: Implement the layout**

`calculate_wide_mode_layout` always uses home 21, separator 3, away 21, `score_column` 47 and `clock_column` 55. Remove the branches on column width, because the app only uses 60.

- `max_goal_types_width`: the measured width, without the old cap of 6.
- `max_player_name_width`: the measured width, at most 15 and at most `21 + 3 - 1 - 5 - max_goal_types_width`.

- [ ] **Step 3: Implement the lines**

- Home scorers lose their leading space. The home side is padded to 24 characters, so away scorers start in column 25. Remove `away_start_spacing`.
- Shorten names with `IntelligentTruncator::truncate_player_name(name, width, Some(5))`. It keeps endings such as "A." that tell players apart.
- A row without a play icon keeps an empty column for it, on both sides.
- Live games: score padded to 7, a space, then the clock.
- Series dots move from the end of the line to after each team name, inside its 21 columns, as in single-column mode. At the end of the line they no longer fit. A long team name is shortened to leave room for them.

- [ ] **Step 4: Update the old tests**

- `test_wide_mode_layout_calculation`: 21, 21, 3.
- `test_wide_mode_layout_with_normal_column_width`: 21, 21, 3, and goal types up to 8.
- Delete `test_wide_mode_layout_proportional_spacing`. There is only one set of widths now.
- `game_display_integration_tests.rs`: team widths `<= 21`. In the diverse content test, names `>= 8` and goal types `<= 8`.

Run: `cargo test --all-features`
Expected: PASS

- [ ] **Step 5: Look at it**

Run `cargo run --release -- --once --wide --date 2026-12-19` in a terminal of at least 136 columns.
Expected: every away scorer starts under its team name.

- [ ] **Step 6: Commit**

`git commit -m "fix: line up away scorers in wide mode"`

---

### Task 4: Blue playoff line in the standings

**Files:**
- Modify: `src/teletext_ui/standings_display.rs:39-54`
- Test: a new `tests` module in the same file

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn test_playoff_line_is_a_blue_block_line() {
    // set_playoffs_lines(&[4]), then render the row for position 5
    for (compact, width) in [(false, 48), (true, 24)] {
        assert!(buffer.contains(&format!("\x1b[38;5;21m{}\x1b[0m", "▀".repeat(width))));
        assert!(!buffer.contains('─'));
    }
}
```

Run: `cargo test --all-features playoff_line`
Expected: FAIL

- [ ] **Step 2: Implement**

`render_standings_separator` draws `▀` in `header_bg()`. Remove `dim_code`.

Run: `cargo test --all-features`
Expected: PASS

- [ ] **Step 3: Check by hand**

In a light and a dark theme, open the games, standings (`s`) and calendar (`k`) pages, resize the window, and press `r` to see the spinner. Repeat inside tmux if you use it. Also run `--once --compact`.
Expected: black everywhere, no light cells or stripes.

- [ ] **Step 4: Commit**

`git commit -m "fix: draw the standings playoff line in teletext blue"`
