---
version: 1
slug: "app-ui-src"
primary_target: "app/ui/src"
related_targets: []
---

# Surface: Ripple main instrument window (app/ui)

Scope: the whole desktop window (top bar, waveform view, signal bar, measurement strip, right control panel, sheets and popovers). Mode: Operate. Audience and job: see PRODUCT.md. Constraints: every function and shortcut stays; waveform is the hero; dark default with light option; controls in a right-hand panel; WebGL renderer and IPC unchanged.

## Direction contract

THESIS: The category standard (the owner's choice): a modern bench-scope application executed at Keysight / R&S MXO / Saleae Logic 2 / Linear polish. It refuses the generic dark "settings page next to a chart": an endless scrolling form, rounded cards with side bars, and flat text toolbars.

OWN-WORLD: Layered neutral greys (darkest = the plot, then the app ground, panels, then raised controls) with hairline borders and 4–6 px radii. One UI accent (blue) for focus and selection only. Run is green and Stop is red. Channels follow the bench convention: CH1 yellow, CH2 cyan, Math magenta, Ref grey. Inter (tabular numerals) for every label, heading and control name; JetBrains Mono only for live numeric values (readouts, stepper values, measurements, values redrawn every frame on the canvas) and decoded hex/ASCII, because its fixed-width figures keep changing numbers from jittering. Compact 28 px controls, segmented buttons, steppers, consistent icon stroke.

STORY: At a glance the user sees whether the scope is running or triggered, what each channel is set to, and the key numbers. They change any setting in one or two clicks or one key, and find advanced tools without scrolling.

FIRST VIEWPORT: Top toolbar (44 px): the brand, a large Run/Stop state button, Single and Auto-set, acquisition readouts (rate, record), the trigger summary, and on the right the source, file actions and command palette. The plot fills the centre with a centre-axis ruler and minor ticks. Under the plot sits a signal bar of channel tiles (colour-filled channel tag, V/div, offset, coupling, probe), plus Timebase and Trigger tiles. Clicking a tile opens that tab in the panel. Under it, a compact measurement table strip. On the right, a vertical icon tab rail plus one panel page at a time (Channels, Horizontal/Acquire, Trigger, Measure, Display, Analyze, Decode, Tools). Signature move: the signal bar of channel tiles, the convention of high-end scopes, as the main way to read and select settings.

FORM: canon (standing exit, chosen by the owner) · seed:4176a0dd82d3c8a6

FINISH: unreviewed and undocumented is unfinished; this build ends with the finish review, the verdict, DESIGN.md, and every shipping raster carrying its provenance
