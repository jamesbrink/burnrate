---
layout: home

hero:
  name: Burnrate
  text: Know your burn before it knows you.
  tagline: >-
    A pure-Rust egui menu-bar monitor for 18 AI coding harnesses, direct APIs, and AWS Cost Explorer —
    live quotas, credits, spend, desktop alerts, and local insights in one glance.
  image:
    src: /screenshots/tray.png
    alt: Burnrate menu-bar Quick HUD popover showing live quota meters and local burn
  actions:
    - theme: brand
      text: Get Started
      link: /guide/what-is-burnrate
    - theme: alt
      text: Download
      link: https://github.com/jamesbrink/burnrate/releases/latest
    - theme: alt
      text: View on GitHub
      link: https://github.com/jamesbrink/burnrate

features:
  - icon: 🔥
    title: 18 providers, one glance
    details:
      Claude Code, Codex, Antigravity, GitHub Copilot, Nous Portal, OpenRouter, Runpod, DeepSeek, Anthropic/OpenAI Admin APIs, AWS Cost Explorer, and 7 local agent harnesses side by side.
  - icon: 👥
    title: Multi-account & device auth
    details:
      Sign in extra Claude Code and Codex accounts in isolated CLI directories via browser OAuth, Codex --device-auth, or long-lived claude setup-token, plus monitor your active Antigravity CLI login.
  - icon: 🔔
    title: Smart quota & error alerts
    details:
      Per-account, per-quota threshold sliders (5-hour, weekly, credits, budgets) and session-expired alerts with native macOS UNUserNotificationCenter click-to-open and Linux notify-send icons.
  - icon: 🛡️
    title: Cost-safe AWS guardrails
    details:
      AWS Cost Explorer defaults to Manual-only, persists cached snapshots in SQLite across restarts, previews monthly API cost for custom schedules, and enforces a hard per-page monthly request cap.
  - icon: ⚡
    title: Pure Rust + egui native app
    details:
      Zero WebView, zero Node.js runtime — GPU-rendered egui with native SF Pro typography, live menu-bar readout, non-activating Quick HUD over fullscreen apps, and Hide Dock icon mode.
  - icon: 📊
    title: Cross-harness Local Insights
    details:
      Powered by scriber 0.17 across 21 local coding-agent harnesses — interactive 14-day burn charts, prompt-cache hit rates, median p50 turn duration, canonical git worktree rollups, and cross-harness tool capabilities.
---

<span class="br-kicker">Zero-config auto-discovery · 18 providers</span>

## Every harness in your stack, out of the box

Burnrate discovers installed CLIs, local sessions, AWS profiles, and API key environment variables automatically across macOS and Linux.

<div class="br-providers">
  <span class="br-pill sub"><span class="dot"></span>Claude Code</span>
  <span class="br-pill sub"><span class="dot"></span>OpenAI Codex</span>
  <span class="br-pill sub"><span class="dot"></span>Antigravity</span>
  <span class="br-pill sub"><span class="dot"></span>GitHub Copilot</span>
  <span class="br-pill sub"><span class="dot"></span>Nous Portal</span>
  <span class="br-pill cloud"><span class="dot"></span>AWS Cost Explorer</span>
  <span class="br-pill cloud"><span class="dot"></span>OpenRouter</span>
  <span class="br-pill cloud"><span class="dot"></span>Runpod</span>
  <span class="br-pill cloud"><span class="dot"></span>DeepSeek</span>
  <span class="br-pill cloud"><span class="dot"></span>Anthropic API</span>
  <span class="br-pill cloud"><span class="dot"></span>OpenAI API</span>
  <span class="br-pill local"><span class="dot"></span>Gemini CLI</span>
  <span class="br-pill local"><span class="dot"></span>Pi</span>
  <span class="br-pill local"><span class="dot"></span>OMP</span>
  <span class="br-pill local"><span class="dot"></span>OpenCode</span>
  <span class="br-pill local"><span class="dot"></span>Cline</span>
  <span class="br-pill local"><span class="dot"></span>Roo Code</span>
  <span class="br-pill local"><span class="dot"></span>OpenClaw</span>
</div>

<span class="br-kicker">Every quota · One dashboard</span>

## Watch the burn, not the dashboards

No more tab-cycling through six provider consoles. Burnrate unifies every bounded meter on the same **usage-consumed** scale and alerts you before a window runs dry.

<div class="br-meters">
  <div class="br-meter">
    <span class="row"><span>claude · 5-hour</span><span class="val">76% left</span></span>
    <span class="track"><span class="fill ok" style="--w: 24%; --d: 0.05s"></span></span>
  </div>
  <div class="br-meter">
    <span class="row"><span>codex · weekly</span><span class="val">69% left</span></span>
    <span class="track"><span class="fill ok" style="--w: 31%; --d: 0.15s"></span></span>
  </div>
  <div class="br-meter">
    <span class="row"><span>openrouter · credits</span><span class="val">$121.40 / $150</span></span>
    <span class="track"><span class="fill warn" style="--w: 81%; --d: 0.25s"></span></span>
  </div>
  <div class="br-meter">
    <span class="row"><span>aws · month-to-date</span><span class="val">$86.20 / $250</span></span>
    <span class="track"><span class="fill ok" style="--w: 34%; --d: 0.35s"></span></span>
  </div>
</div>

<div class="br-shot">

![Burnrate native egui Dashboard showing live KPIs, category filters, and quota cards across Claude Code, Codex, Antigravity, and OpenRouter](/screenshots/preferences.png)

</div>

_The full Dashboard: drag-reorderable provider cards, live KPI strip, category filters, and keyboard shortcuts (`⌘1–4`, `⌘F`, `⌘N`, `⌘R`)._

<span class="br-kicker">Local analytics & cost safety</span>

## Deep insights without surprise bills

<div class="br-gallery">
  <div class="br-gallery-card">
    <img src="/screenshots/insights.png" alt="Burnrate Local Insights showing 14-day combined daily burn chart, top models, and top projects" />
    <div class="caption">
      <strong>Local Insights</strong> — 14-day interactive daily spend chart, prompt-cache hit rate, median p50 turn latency, canonical git worktree project rollups, and top models across 21 local coding-agent harnesses via scriber 0.17.
    </div>
  </div>
  <div class="br-gallery-card">
    <img src="/screenshots/settings.png" alt="Burnrate Settings showing Menu Bar Indicator, Hide Dock icon, Open at Login, and AWS Cost Safety guardrails" />
    <div class="caption">
      <strong>AWS Cost Safety &amp; Alerts</strong> — Manual-only default, live monthly API cost estimator, hard per-page request cap, Menu Bar indicator modes, and per-quota notifications.
    </div>
  </div>
</div>

<span class="br-kicker">Install</span>

## Up and burning in a minute

Grab a signed macOS `.dmg` from
[GitHub Releases](https://github.com/jamesbrink/burnrate/releases/latest), or
install directly from Cargo or Nix:

::: code-group

```sh [cargo]
cargo install burnrate
```

```sh [cargo (no updater)]
cargo install burnrate --no-default-features
```

```sh [nix]
nix run github:jamesbrink/burnrate
```

:::

See the [installation guide](/guide/installation) for signed macOS builds, Linux setup, and optional update channels.
