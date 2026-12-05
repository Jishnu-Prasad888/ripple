---
name: Ripple
description: A bench-scope application for the Hantek 6022BE, executed at category-standard polish.
colors:
  screen: "#08090b"
  sunken: "#0d0e10"
  chrome: "#121316"
  raised: "#1a1c20"
  line: "#24262b"
  line-strong: "#33363d"
  text: "#e9eaec"
  text-dim: "#a0a4ab"
  text-faint: "#858991"
  accent: "#5c9dff"
  run: "#34d17a"
  stop: "#f25555"
  warn: "#f5a524"
  error: "#ff5c5c"
  ch1: "#ffd43b"
  ch2: "#38d2f0"
  math: "#f064d8"
  ref: "#a6abb4"
  cursor: "#eceef1"
  tag-ink: "#0b0c0e"
  screen-light: "#ffffff"
  sunken-light: "#e8eaed"
  chrome-light: "#f3f4f6"
  raised-light: "#ffffff"
  line-light: "#dcdfe3"
  line-strong-light: "#c5c9cf"
  text-light: "#16181b"
  text-dim-light: "#4f5560"
  text-faint-light: "#6b717a"
  accent-light: "#1f6be0"
  run-light: "#15994f"
  stop-light: "#d23434"
  warn-light: "#b86e00"
  error-light: "#d23434"
  ch1-light: "#b08400"
  ch2-light: "#0a8aa6"
  math-light: "#b52aa2"
  ref-light: "#6b717b"
  tag-ink-light: "#ffffff"
typography:
  title:
    fontFamily: "Inter Variable, Inter, system-ui, sans-serif"
    fontSize: "14px"
    fontWeight: 650
    lineHeight: 1.4
    letterSpacing: "-0.01em"
  body:
    fontFamily: "Inter Variable, Inter, system-ui, sans-serif"
    fontSize: "13px"
    fontWeight: 450
    lineHeight: 1.4
    fontFeature: "\"cv11\", \"ss01\", \"tnum\""
  label:
    fontFamily: "Inter Variable, Inter, system-ui, sans-serif"
    fontSize: "12px"
    fontWeight: 550
    lineHeight: 1.4
  label-strong:
    fontFamily: "Inter Variable, Inter, system-ui, sans-serif"
    fontSize: "12px"
    fontWeight: 650
    lineHeight: 1.4
  caption:
    fontFamily: "Inter Variable, Inter, system-ui, sans-serif"
    fontSize: "11px"
    fontWeight: 600
    lineHeight: 1
    letterSpacing: "0.01em"
  tag:
    fontFamily: "Inter Variable, Inter, system-ui, sans-serif"
    fontSize: "10.5px"
    fontWeight: 700
    lineHeight: 1
  value-readout:
    fontFamily: "JetBrains Mono Variable, JetBrains Mono, ui-monospace, monospace"
    fontSize: "16px"
    fontWeight: 500
    lineHeight: 1.2
    letterSpacing: "-0.01em"
    fontFeature: "\"tnum\""
  value-tile:
    fontFamily: "JetBrains Mono Variable, JetBrains Mono, ui-monospace, monospace"
    fontSize: "13.5px"
    fontWeight: 500
    lineHeight: 1
  value-control:
    fontFamily: "JetBrains Mono Variable, JetBrains Mono, ui-monospace, monospace"
    fontSize: "13px"
    fontWeight: 500
    lineHeight: 1
    fontFeature: "\"tnum\""
  value-small:
    fontFamily: "JetBrains Mono Variable, JetBrains Mono, ui-monospace, monospace"
    fontSize: "12px"
    fontWeight: 500
    lineHeight: 1
  value-micro:
    fontFamily: "JetBrains Mono Variable, JetBrains Mono, ui-monospace, monospace"
    fontSize: "10.5px"
    fontWeight: 400
    lineHeight: 1.4
rounded:
  tag: "3px"
  key: "4px"
  sm: "5px"
  md: "7px"
  sheet: "8px"
  pill: "9px"
spacing:
  hair: "2px"
  xs: "4px"
  sm: "6px"
  md: "8px"
  lg: "10px"
  xl: "12px"
  section-x: "16px"
  section-y: "14px"
components:
  toolbar:
    backgroundColor: "{colors.chrome}"
    height: "44px"
    padding: "0 8px 0 14px"
  run-key-live:
    backgroundColor: "{colors.run}"
    textColor: "#06120b"
    typography: "{typography.title}"
    rounded: "{rounded.sm}"
    height: "32px"
    padding: "0 14px 0 12px"
  run-key-stopped:
    backgroundColor: "{colors.stop}"
    textColor: "#190505"
    typography: "{typography.title}"
    rounded: "{rounded.sm}"
    height: "32px"
    padding: "0 14px 0 12px"
  button-transport:
    backgroundColor: "{colors.raised}"
    textColor: "{colors.text}"
    rounded: "{rounded.sm}"
    height: "28px"
    padding: "0 11px"
  button-small:
    backgroundColor: "{colors.raised}"
    textColor: "{colors.text}"
    typography: "{typography.label}"
    rounded: "{rounded.sm}"
    height: "28px"
    padding: "0 10px"
  button-ghost:
    backgroundColor: "transparent"
    textColor: "{colors.text-dim}"
    rounded: "{rounded.sm}"
    height: "30px"
    padding: "0 12px"
  button-primary:
    backgroundColor: "{colors.accent}"
    textColor: "#ffffff"
    rounded: "{rounded.sm}"
    height: "30px"
    padding: "0 12px"
  icon-button:
    backgroundColor: "transparent"
    textColor: "{colors.text-faint}"
    rounded: "{rounded.sm}"
    size: "26px"
  stepper:
    backgroundColor: "{colors.sunken}"
    textColor: "{colors.text}"
    typography: "{typography.value-control}"
    rounded: "{rounded.sm}"
    height: "28px"
    width: "150px"
  segmented:
    backgroundColor: "{colors.sunken}"
    textColor: "{colors.text-dim}"
    typography: "{typography.label}"
    rounded: "{rounded.sm}"
    padding: "2px"
  segmented-on:
    backgroundColor: "{colors.raised}"
    textColor: "{colors.text}"
    rounded: "{rounded.tag}"
    height: "22px"
    padding: "0 9px"
  select:
    backgroundColor: "{colors.sunken}"
    textColor: "{colors.text}"
    typography: "{typography.body}"
    rounded: "{rounded.sm}"
    height: "28px"
    width: "150px"
  switch:
    backgroundColor: "{colors.sunken}"
    rounded: "{rounded.pill}"
    height: "18px"
    width: "32px"
  rail-tab:
    backgroundColor: "transparent"
    textColor: "{colors.text-faint}"
    typography: "{typography.caption}"
    rounded: "{rounded.md}"
    height: "50px"
    width: "58px"
  rail-tab-active:
    backgroundColor: "{colors.accent}"
    textColor: "{colors.text}"
  channel-card:
    backgroundColor: "{colors.raised}"
    rounded: "{rounded.md}"
    padding: "0 10px 10px"
  channel-tag:
    backgroundColor: "{colors.ch1}"
    textColor: "{colors.tag-ink}"
    typography: "{typography.label-strong}"
    rounded: "{rounded.key}"
    height: "20px"
    padding: "0 7px"
  signal-tile:
    backgroundColor: "{colors.screen}"
    textColor: "{colors.text}"
    typography: "{typography.value-tile}"
    rounded: "{rounded.sm}"
    height: "40px"
    padding: "0 10px"
  signal-tile-selected:
    backgroundColor: "{colors.raised}"
  readout-chip:
    backgroundColor: "{colors.screen}"
    textColor: "{colors.text}"
    typography: "{typography.value-small}"
    rounded: "{rounded.key}"
    height: "24px"
    padding: "0 8px"
  measurement-cell:
    backgroundColor: "{colors.chrome}"
    textColor: "{colors.text}"
    typography: "{typography.value-readout}"
    padding: "7px 14px"
  sheet:
    backgroundColor: "{colors.raised}"
    textColor: "{colors.text}"
    rounded: "{rounded.sheet}"
    width: "380px"
  field:
    backgroundColor: "{colors.sunken}"
    textColor: "{colors.text}"
    typography: "{typography.body}"
    rounded: "{rounded.sm}"
    padding: "7px 9px"
---

# Design System: Ripple

## Overview

**Creative North Star: "The Bench Instrument"**

Ripple looks like the front panel of a modern bench oscilloscope, drawn with the restraint of a good desktop tool. The waveform owns the window; everything else is a stack of quiet grey surfaces that step up in lightness as they move away from the signal, held together by one-pixel hairlines and small, consistent radii. The conventions of the category are embraced, not reinterpreted: a lit Run/Stop key, a row of channel-coloured settings tiles under the plot, a vertical tab rail beside one control page, a compact measurement table.

Density is that of a professional instrument: 28 px controls, 12 to 13 px Inter labels, and every live number set in JetBrains Mono so changing figures never shift. Colour is rationed by meaning. Channel colours belong to the signals and to whatever names a signal; green, red and amber belong to instrument state; one blue marks focus and selection. Nothing else is coloured.

Dark is the default, with a light theme that mirrors every role rather than inverting it: the plot becomes white paper, the traces darken to stay legible, the surface order holds.

**Key Characteristics:**
- Layered neutral greys, darkest at the plot, lightest on raised controls.
- Hairline borders and 3 to 8 px radii; no decorative shadows on resting surfaces.
- One UI accent (blue) for focus and selection only.
- Inter for every name; JetBrains Mono for every live value.
- Channel identity carried by a solid colour tag with a text label, never hue alone.
- 140 ms transitions on a decelerating curve; all of it off under reduced motion.

## Colors

A neutral grey instrument body on which colour only ever means a signal, a state, or the user's focus.

### Primary
- **Instrument Blue** (accent / accent-light): the single UI accent. Focus rings, the active rail tab tint and icon, text caret and selection, the switch's on state, the primary sheet button (mixed 70% toward black), the paused/history state in the toolbar, and the brand mark. It never decorates.

### Secondary: state colours
- **Run Green** (run): the lit Run/Stop key while acquiring, the "Triggered" state pill, the connected-source dot, success toasts.
- **Stop Red** (stop): the Run/Stop key when stopped, the disconnected-source dot.
- **Amber Warn** (warn): digital-zoom gain notes, warning badges, the waiting and single-armed states.
- **Fault Red** (error): clipping, lost samples, decode errors, the recording indicator.

### Tertiary: channel colours
- **CH1 Yellow** (ch1), **CH2 Cyan** (ch2), **Math Magenta** (math), **Ref Grey** (ref): the bench convention. They colour the trace, its axis marker, its signal tile tag, its channel-card tag and selected border, and its measurement tags. The light theme uses deepened variants (ch1-light and so on) so traces hold contrast on white.
- **Tag Ink** (tag-ink / tag-ink-light): text on a solid channel tag, near-black in dark, white in light.

### Neutral
- **Plot Black** (screen): the waveform screen, the darkest layer; white paper in light.
- **Well** (sunken): inset controls: steppers, selects, segmented tracks, fields, keycaps.
- **Body** (chrome): the app ground, the panel, the measurement strip. The toolbar sits at chrome mixed 55% with raised; the rail at chrome mixed 70% with sunken.
- **Raised** (raised): buttons, channel cards, the selected segment, sheets, popovers, a selected signal tile.
- **Hairline** (line) and **Strong Hairline** (line-strong): dividers between regions use line; control outlines and sheet borders use line-strong.
- **Ink, Dim Ink, Faint Ink** (text, text-dim, text-faint): values and titles; control labels and inactive buttons; units, hints, empty states and inactive rail tabs.
- **Cursor** (cursor): measurement cursors on the plot.

### Named Rules
**The Meaning-Only Colour Rule.** Every coloured pixel is a signal (channel colour), a state (run, stop, warn, error) or the user's focus (accent). If it is none of these it is grey.

**The One Accent Rule.** Blue marks focus and selection, plus the three uses the build gives it: the paused state, a sheet's primary action and the brand mark. Selected channel things take the channel's colour, not blue.

**The Tinted State Rule.** State is shown as a tinted fill (11 to 16% of the colour) with a 34 to 55% border and full-strength text, except the Run/Stop key, which is solid because it is the one control read from across the bench.

## Typography

**UI Font:** Inter Variable (with Inter, system-ui), features cv11 and ss01, tabular numerals on.
**Value Font:** JetBrains Mono Variable (with JetBrains Mono, ui-monospace).

**Character:** Inter names things; JetBrains Mono measures them. The split is functional: fixed-width figures keep values that redraw every frame from jittering.

### Hierarchy
- **Title** (650, 14px, -0.01em): panel page title, sheet title (700 there), the brand word, the Run/Stop key.
- **Body** (450, 13px, 1.4): control labels, list items, sheet prose.
- **Label** (550, 12px): toolbar fact keys, buttons, segmented options, hints.
- **Label Strong** (650, 12px): section titles inside a panel page, channel tag text.
- **Caption** (600, 11px, 0.01em): rail tab labels, gain notes.
- **Tag** (700, 10.5px): the tiny solid source tag in the measurement table and keycaps.
- **Value Readout** (mono 500, 16px, -0.01em): the measurement table value; 15px when the table is tight.
- **Value Tile** (mono 500, 13.5px): the main line of a signal tile (V/div, s/div, trigger level).
- **Value Control** (mono 500, 13px): stepper values.
- **Value Small** (mono 500, 12px): toolbar facts (rate, record, trigger summary), readout chips.
- **Value Micro** (mono 400, 10.5 to 11px): measurement statistics, axis labels, decode hex.

### Named Rules
**The Names-and-Numbers Rule.** If it changes while the scope runs, or it is decoded data, it is JetBrains Mono. If it names something, it is Inter. Unit keys inside a value line (the "min", "max" of statistics) return to Inter.

**The No-Caps Rule.** Labels are sentence case at normal tracking. The only uppercase in the build is decoded-data flags in the decode table.

## Layout

A fixed instrument grid: a 44 px toolbar across the top; below it the stage (plot, then signal bar inside the plot's bottom gutter, then the measurement table) on the left; the control panel on the right as a 320 px page plus a 64 px icon rail. The panel page collapses to zero width; the rail stays. The plot keeps every remaining pixel.

The plot reserves gutters of 24 px left and right, 22 px top and 52 px bottom; the signal bar of tiles sits centred in the bottom gutter. The measurement table is an auto-fill grid of cells at least 200 px wide, divided by hairlines rather than gaps.

The toolbar never wraps: every item keeps its natural width, and at narrow widths content drops by priority in five cumulative fit levels (secondary keys, badges, trigger key and source text, low-priority facts, brand word and palette keycap).

Spacing is a small step scale of 2, 4, 6, 8, 10, 12 px for gaps inside controls and rows, with panel sections padded 14 px top, 16 px sides and bottom. Control rows are 28 px minimum; rows inside a list sit 8 px apart.

**The Plot-Keeps-the-Rest Rule.** Nothing claims width or height from the plot except the toolbar, the measurement table and the panel; overlays live inside the plot's gutters.

## Elevation & Depth

Depth is tonal: surfaces step from plot to well to body to raised, separated by hairlines, and the resting interface carries no shadows. Shadows appear only on things that float above the window (popovers, sheets, the command palette) and as two tiny exceptions that read as material: the selected segment's 1 px drop and the state LED halo.

### Shadow Vocabulary
- **Popover** (`0 12px 32px rgb(0 0 0 / 0.42), 0 2px 6px rgb(0 0 0 / 0.28)`; light `0 12px 32px rgb(20 24 30 / 0.16), 0 2px 6px rgb(20 24 30 / 0.08)`): toolbar badge popovers.
- **Sheet** (`0 18px 50px rgb(0 0 0 / 0.45), 0 2px 6px rgb(0 0 0 / 0.3)`; light `0 18px 50px rgb(20 30 40 / 0.18), 0 2px 6px rgb(20 30 40 / 0.1)`): floating sheets and the command palette.
- **Selected segment** (`inset 0 0 0 1px line-strong, 0 1px 2px rgb(0 0 0 / 0.25)`): the chosen option in a segmented control.
- **Focus** (`0 0 0 1px chrome, 0 0 0 3px accent at 75%`): every keyboard focus.

**The Flat-at-Rest Rule.** If it does not float over the window, it has no shadow; it gets its separation from a surface step and a hairline.

## Shapes

Small, consistent radii on everything rectangular: 5 px on controls (buttons, steppers, selects, segmented tracks, tiles), 7 px on containers (channel cards, rail tabs, popovers, sub-lists), 8 px on sheets, 3 to 4 px on the small solid tags and inner segments. Circles are reserved for indicator dots (state LED, run lamp, source dot, badge dot); the switch is a full pill. Borders are always 1 px. Icons are 16 px stroked line icons on a 24-unit grid, 1.7 stroke, round caps and joins; the brand mark is a single damped-ripple stroke.

**The Nested Radius Rule.** A tag inside a tile insets 2 px and drops its radius by about 2 px (tile 5, block 3.5; chip 4, tag 3), so corners stay concentric.

## Components

### Toolbar and Run/Stop key
The instrument's front strip: 44 px high, a hairline below, on a surface between chrome and raised.
- **Run/Stop key:** 32 px, solid run-green while acquiring and solid stop-red when stopped, with dark ink (white on stop in light theme), a dimmed 8 px lamp, 650 weight at 14px. Hover mixes 12% white in. It is the only solid state fill in the window.
- **State pill:** 28 px, tinted with the current tone (run, stop, warn, or accent for paused) and an 8 px LED with a 3 px halo; the paused LED becomes two bars.
- **Transport buttons** (Single, pause, Auto-set): raised fill, strong hairline, 28 px.
- **Facts:** key in faint Inter 12px, value in mono 12px, cells divided by hairlines.
- **Tool buttons:** borderless 28 px icon buttons in dim ink, hover tint; toggled on, they take an accent tint.
- **Command palette trigger:** a sunken well with a keycap.

### Tab rail and pages
- **Rail:** 64 px column, icon over a caption-size label in a 58 x 50 px tab, 7 px radius. Inactive tabs are faint; hover lifts to text with a hover tint; the active tab gets a 15% accent fill, text ink and an accent icon.
- **Page:** 44 px header with the title, then sections divided by hairlines, padded 14/16 px, each with a 12px 650 title. A section about one channel prefixes its title with an 8 px square in that channel's colour.

### Controls
Every control is 28 px tall.
- **Stepper:** sunken well, strong hairline, 26 px step keys either side of a centred mono value; hover strengthens the border, focus-within turns it accent.
- **Segmented control:** sunken track with 2 px padding; options are 22 px, dim ink; the selected option is raised with an inset hairline and a 1 px drop.
- **Select:** sunken well, 150 px (70 px narrow), drawn chevron.
- **Switch:** 32 x 18 px pill, sunken off, filled on with the accent or, inside a channel card, with the channel colour.
- **Buttons:** small (raised, 28 px), ghost (transparent with hairline, 30 px), primary (accent darkened 30%, white, 30 px). Disabled at 40 to 45% opacity.

### Channel cards
Raised containers on the panel body, 7 px radius, 1 px hairline, 10 px inner padding. The 40 px header carries the solid channel tag (20 px, 4 px radius, 700 weight), a right-aligned gain note (amber when the V/div is digital zoom) and the channel switch. Selected cards take a border of the channel colour at 55%; disabled cards dim the tag and body. Decoder lanes reuse the same card.

### Signal tiles
The signature component: two-line settings tiles drawn on the canvas in the plot's bottom gutter, one per enabled channel plus Trig and Time.
- **Shape:** 40 px high, 5 px radius, 1 px hairline, plot colour at 90% so the grid shows faintly through.
- **Colour block:** a solid block in the source's colour inset 2 px, carrying the centred label (CH1, CH2, Trig) in tag ink; Time uses a raised block with dim text.
- **Lines:** the main setting in mono 13.5px on top; details below in Inter 11px joined by faint middle dots, with digital-zoom in amber and clipping in red.
- **Selected:** raised fill and a border in the channel's colour.
- **Behaviour:** clicking the block opens that page in the panel; the value lines are wheel- and double-click editable.
A single-line **readout chip** (24 px, 4 px radius) uses the same grammar for compact readouts.

### Measurement table
A strip under the plot on the body surface: a grid of cells at least 200 px wide, divided by hairlines. Each cell has the solid source tag (16 px, 3 px radius, 10.5px 700), the measurement name in dim Inter 13px, the value right-aligned in mono 16px, and optional statistics beneath in mono 10.5px with Inter keys.

### Sheets
Floating panels for tools, settings and help: raised, strong hairline, 8 px radius, the sheet shadow, 380 px wide (palette 600 px, Bode 560 px), opening by fading in from 6 px above. Head carries a 14px 700 title and a close icon; body is 16 px padded; actions right-aligned. Fields are sunken wells that turn accent on focus. The command palette is a 48 px borderless input over a list of 34 px rows with keycaps.

### Badges, chips and toasts
Toolbar chips are 24 px outlined in strong hairline; at warn or error they take the tinted-state treatment with a 7 px dot, and open a popover. Toasts take a border in the state colour.

### Motion
One duration (140 ms) and one curve (`cubic-bezier(0.16, 1, 0.3, 1)`) for every hover, state change, panel collapse, switch and sheet. Popovers rise 3 px, sheets 6 px. The only loop is the recording dot's 1.6 s stepped blink. Under `prefers-reduced-motion: reduce` every transition and animation is cut to 0 ms. No motion is placed on the plot or the per-frame overlay.

## Do's and Don'ts

### Do:
- **Do** step surfaces by lightness in the fixed order screen, sunken, chrome, raised, and separate them with 1 px hairlines.
- **Do** set every value that changes while running, and all decoded data, in JetBrains Mono with tabular figures; set every name in Inter.
- **Do** keep every control 28 px tall, with 5 px radius, and 7 px on containers.
- **Do** carry channel identity with a solid colour tag that also says CH1, CH2, M or R, never with colour alone.
- **Do** show state as a tinted fill, a stronger border and full-strength text; reserve the solid fill for the Run/Stop key.
- **Do** use 140 ms on `cubic-bezier(0.16, 1, 0.3, 1)` for interface transitions, and honour reduced motion.
- **Do** mirror every role in the light theme, deepening channel colours so traces hold contrast on white.

### Don't:
- **Don't** use the blue accent for anything beyond focus, selection, the paused state, a sheet's primary action and the brand mark.
- **Don't** colour a surface, border or text that is not a signal, a state or focus.
- **Don't** put shadows on resting surfaces; only floating popovers and sheets lift.
- **Don't** build a long scrolling form, rounded cards with coloured side bars, or a flat text-only toolbar.
- **Don't** add animation to the plot, the overlay or anything redrawn each frame.
- **Don't** use uppercase labels or letter-spaced kickers; labels are sentence case.
