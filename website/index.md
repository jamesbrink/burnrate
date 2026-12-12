---
layout: home

hero:
  name: Burnrate
  text: Know your burn before it knows you.
  tagline: >-
    A pure-Rust menu-bar monitor for 18 AI coding harnesses, API providers, and cloud billing —
    Claude Code, Codex, Antigravity, Copilot, Nous, OpenRouter, Runpod, DeepSeek, AWS, and claudex local insights in one glance.
  image:
    src: /screenshots/tray.png
    alt: Burnrate menu-bar popover with live quota meters for each account
  actions:
    - theme: brand
      text: Get Started
      link: /guide/what-is-burnrate
    - theme: alt
      text: Download
      link: https://github.com/jamesbrink/burnrate/releases/latest

features:
  - icon: 🔥
    title: 18 providers, one glance
    details:
      Claude Code, Codex, Antigravity, GitHub Copilot, Nous Portal, OpenRouter, Runpod, DeepSeek, Anthropic/OpenAI Admin APIs, AWS Cost Explorer, and 7 local agent harnesses side by side.
  - icon: 👥
    title: True multi-account & device auth
    details:
      Sign in extra Claude Code, Codex, and Antigravity accounts via browser OAuth, Codex --device-auth, or long-lived claude setup-token. Each account stays isolated in its own CLI dir.
  - icon: 🔔
    title: Smart quota & error notifications
    details:
      Per-account, per-quota threshold sliders (5-hour, weekly, credits, budgets) and session-expired alerts with native macOS UNUserNotificationCenter click-to-open and Linux notify-send icons.
  - icon: 🛡️
    title: Cost-safe AWS controls
    details:
      AWS Cost Explorer defaults to Manual-only, persists snapshots in SQLite across restarts, previews monthly API cost for custom schedules, and enforces a hard per-page monthly request cap.
  - icon: ⚡
    title: Pure Rust + egui native app
    details:
      Zero WebView, zero Node.js runtime — fast GPU-rendered egui interface with native SF Pro typography, live menu-bar readout, non-activating HUD popover, and Hide Dock icon mode.
  - icon: 📊
    title: Cross-harness Local Insights
    details:
      Embedded claudex 0.16 indexes all 11 local agent session sources for today, 7-day, month-to-date, and projected API-equivalent burn with interactive 14-day charts.
---

<span class="br-kicker">Every quota · One popover</span>

## Watch the burn, not the dashboards

No more tab-cycling through five provider consoles. Burnrate keeps every
account's meters in your menu bar and warns you before a window runs dry.

<div class="br-meters">
  <div class="br-meter">
    <span class="row"><span>claude · 5-hour</span><span class="val">70%</span></span>
    <span class="track"><span class="fill ok" style="--w: 70%; --d: 0.05s"></span></span>
  </div>
  <div class="br-meter">
    <span class="row"><span>codex · weekly</span><span class="val">100%</span></span>
    <span class="track"><span class="fill ok" style="--w: 100%; --d: 0.2s"></span></span>
  </div>
  <div class="br-meter">
    <span class="row"><span>openrouter · credits</span><span class="val">$58.60</span></span>
    <span class="track"><span class="fill warn" style="--w: 47%; --d: 0.35s"></span></span>
  </div>
  <div class="br-meter">
    <span class="row"><span>aws · month-to-date</span><span class="val">$86.20</span></span>
    <span class="track"><span class="fill hot" style="--w: 86%; --d: 0.5s"></span></span>
  </div>
</div>

<div class="br-shot">

![Burnrate Preferences window showing per-account usage across Claude Code, Codex, Runpod, and OpenRouter](/screenshots/preferences.png)

</div>

_The Preferences window: accounts on the left, live usage on the right._

<span class="br-kicker">Install</span>

## Up and burning in a minute

Grab a native bundle from
[GitHub Releases](https://github.com/jamesbrink/burnrate/releases/latest), or
build from the crate or flake:

::: code-group

```sh [cargo]
cargo install burnrate
```

```sh [nix]
nix run github:jamesbrink/burnrate
```

:::

See the [installation guide](/guide/installation) for signed macOS builds and
update channels.
