# Games page layout fixes (version A)

Date: 2026-12-23
Status: approved 2026-12-23

## Goal

Make page 221 easier to read without changing its teletext look. Today white
text disappears on a light terminal theme, scores sit far from the teams, and
wide mode puts away scorers in the wrong place.

**Not included:** period scores, a page number band, blinking scores, a new
spinner, or moving the ▶ mark. Those were version B.

**Must not happen:** new colors, more rows per game, or goal types (`YV`, `IM`)
getting cut off.

## Result

Single column at 80 columns, with one live game:

```
JÄÄKIEKKO                                       SM-LIIGA 221 la 19.12.2026 19:16
RUNKOSARJA
▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀
  KalPa                 -  Tappara                1-3     31:12
  21 Mononen     ▶          4 Blichfeld   ▶ YV
                           29 Rautiainen  ▶ YV
                           31 Räsänen A.  ▶

  KooKoo                -  Pelicans               3-2 rl
   4 Rooba       ▶         26 Fortier     ▶
  44 Rooba       ▶         41 Stapley     ▶
  65 Rooba        VL
```

## Changes

### 1. The page is black by default

- Every screen gets a black background (color 16, which themes don't change):
  games, standings, bracket, calendar, loading and error pages.
- All drawing goes through two places: `render_buffered` (`core.rs`) and
  `build_animation_frame` (`indicators.rs`). Both pass their finished text
  through one helper. It sets black at the start, sets it again after every
  color reset, and ends with a plain reset.
- `--once` doesn't clear the screen, so it first paints a black block as wide
  as the page (80 columns, or 136 with `--wide`) and as tall as its content.
  The shell prompt after it keeps the user's own colors.
- A setting turns this off, and then the terminal's own background shows. It is
  on by default. It is `black_background` in `config.toml`, saved with
  `--set-black-background on|off`, and `LIIGA_BLACK_BACKGROUND` overrides it for
  one run. (Added on request after the first version, which had no setting.)

### 2. The score sits next to the teams

- **Cause:** `calculate_layout` reserves room for scorers to the right of the
  away team's name. The scorers are drawn under the name, so that room stays
  empty.
- **New score column:** one space after the room for the longest scorer name and
  goal types on the page, and never left of column 49, so long team names fit.
  Both teams' scorers count, because they share the same padding. With
  19 December's games it moves from column 67 to 51.
- Start times of scheduled games use the same column.
- **Playoffs:** the score also clears the series dots after a long away team
  name.
- **Live games:** the score uses the score column too, and the clock comes 8
  columns after it. Today the clock is in the score column and the live score
  is 8 columns further right, so live and finished scores don't line up.
- **70 to 79 columns:** the score column is at most the width minus 13, so the
  clock still fits. Player names are shortened if needed, as today.
- **Under 70 columns:** the positions stay as they are now, but live games also
  show the score first and the clock second.

### 3. Wide mode lines up

- Away scorers start exactly under the away team's name. Today they start about
  7 columns to the right of it.
- Each 60-column half becomes: home 21, separator 3, away 21, a space, score 7,
  a space, clock 5. That is 59 columns.
- Scorer lines may use 23 columns: the team box plus the separator, minus one
  blank column. Only the team row has a "-" there. Longer player names are
  shortened.
  Goal types are not.
- Series dots in the playoffs move from the end of the line to after each team
  name, as in single-column mode. They no longer fit at the end.

### 4. Standings line

- The playoff line becomes a blue `▀` line, like the one under the header.
  Today it is a white `─` line, although the code calls it dim.

## Approaches

- **Version A or B:** A has the layout fixes only. B added YLE details on top.
  Niko picked A.
- **Black background:**
  - *One helper where the screen is written* (chosen): small, and new code can't
    forget it.
  - *A shared reset code in every drawing function*: about 35 edits, and one
    missed spot leaves a hole in the background.
  - *Asking the terminal to change its own background*: very little code, but
    not every terminal supports it, and a crash could leave the terminal black.

## Testing

- **Unit tests:**
  - No color reset in a finished frame leaves the background unset, except the
    last one.
  - Live, finished and scheduled games share the score column.
  - The clock fits at 70, 77, 80 and 120 columns with the longest names and goal
    types.
  - Wide mode away scorers start in the same column as the away team's name.
- **Existing tests** that expect the old columns are updated, for example
  `time_column > 60` in `tests/game_display_integration_tests.rs`.
- **By hand:** a light and a dark theme, in interactive mode and with `--once`,
  `--compact` and `--wide`.

## Order of work

1. Black background.
2. Score column and live games.
3. Wide mode.
4. Standings line.

## Calls made without asking

- The standings line is included, although it wasn't in the mockup.
- The live clock moves to the right of the score.
