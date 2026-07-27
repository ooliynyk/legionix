# legionix-ui-preview — contract

Hardware-free WebAssembly visual lab for the production Legionix Slint tree.
It exists for browser inspection of pages, popups, locales, font sizes and
viewport scaling without touching D-Bus, sysfs, firmware or the desktop
session.

## Local contracts

- Compile `../legionix-gui/ui/app.slint` directly. Never copy, fork or
  browser-specialize production components.
- Do not depend on `legionix-core`, `legionix-hal`, `legionixd`, session APIs
  or Linux hardware interfaces. Reusing the GUI string adapter by source path
  is allowed because the preview supplies the minimal i18n facade itself.
- Fixture data is deterministic and dense enough to exercise wrapping. Every
  language switch updates both UI chrome and localized fixture labels; user
  content may remain language-independent.
- Browser callbacks may mirror selections into Slint properties so every
  control can be explored, but must never invent product behavior or hardware
  success.
- Generated `web/pkg/` output stays ignored. Source HTML and the runner script
  remain tracked.

## Verification

`cargo check -p legionix-ui-preview` and
`wasm-pack build --dev --target web --out-dir web/pkg`.
