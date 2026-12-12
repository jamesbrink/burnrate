---
layout: home

hero:
  name: Burnrate
  text: Know your burn before it knows you.
  tagline: >-
    A pure-Rust menu-bar monitor for all your AI coding harnesses, API credits, and AWS spend — live quotas, smart alerts, and 21-source local insights in one glance.
  actions:
    - theme: brand
      text: Download
      link: https://github.com/jamesbrink/burnrate/releases/latest
    - theme: alt
      text: Get Started
      link: /guide/installation
---

<section id="product-tour" class="br-section br-section-first">
  <span class="br-kicker">Interactive Product Tour</span>
  <h2>All your quotas, accounts, and insights — one native window</h2>
  <p class="br-lead">
    Stop tab-cycling through billing consoles. Track live quota windows, multi-account sign-ins, local session spend, and threshold alerts from one fast desktop app.
  </p>
  <ProductShowcase />
</section>

<section class="br-section">
  <span class="br-kicker">Built for Daily Speed</span>
  <h2>Designed to stay out of your way until it matters</h2>
  <div class="br-features-grid">
    <div class="br-feature-card">
      <div class="br-feature-icon" aria-hidden="true">
        <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 2c.5 4.2-2.5 6.4-2.5 9.8a4.5 4.5 0 0 0 9 0c0-2.7-1.6-5.2-3.5-7 .2 1.7-.7 3-2 3.5.7-2.2.3-4.6-1-6.3Z"/><path d="M8.5 14.5A3.5 3.5 0 0 0 12 18a3.5 3.5 0 0 0 3.5-3.5"/></svg>
      </div>
      <h3>18 providers, one unified meter</h3>
      <p>Claude Code, Codex, Antigravity, Copilot, OpenRouter, Runpod, DeepSeek, AWS spend, and 7 local harnesses on one clean scale.</p>
    </div>
    <div class="br-feature-card">
      <div class="br-feature-icon" aria-hidden="true">
        <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4" width="18" height="14" rx="3"/><path d="M8 20h8"/><path d="M12 18v2"/><path d="M7 9h4m-4 3h10"/></svg>
      </div>
      <h3>Pure Rust + egui native speed</h3>
      <p>Zero WebView, zero Node.js runtime. GPU-rendered with wgpu, non-activating Quick HUD over fullscreen apps, and Hide Dock icon mode.</p>
    </div>
    <div class="br-feature-card">
      <div class="br-feature-icon" aria-hidden="true">
        <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2"/><circle cx="9" cy="7" r="4"/><path d="M22 21v-2a4 4 0 0 0-3-3.87"/><path d="M16 3.13a4 4 0 0 1 0 7.75"/></svg>
      </div>
      <h3>Multi-account &amp; device auth</h3>
      <p>Run personal and work Claude Code or Codex accounts in isolated CLI dirs with browser OAuth, <code>--device-auth</code>, or <code>claude setup-token</code>.</p>
    </div>
    <div class="br-feature-card">
      <div class="br-feature-icon" aria-hidden="true">
        <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M18 8A6 6 0 0 0 6 8c0 7-3 9-3 9h18s-3-2-3-9"/><path d="M13.73 21a2 2 0 0 1-3.46 0"/></svg>
      </div>
      <h3>Smart per-quota alerts</h3>
      <p>Set independent thresholds per account and bucket (5-hour, weekly, credits, budgets) with native macOS and Linux click-to-open alerts.</p>
    </div>
    <div class="br-feature-card">
      <div class="br-feature-icon" aria-hidden="true">
        <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 3v18h18"/><rect x="7" y="12" width="3" height="6" rx="1"/><rect x="12" y="8" width="3" height="10" rx="1"/><rect x="17" y="5" width="3" height="13" rx="1"/></svg>
      </div>
      <h3>21-source Local Insights</h3>
      <p>Powered by scriber 0.17 — 14-day burn charts, prompt-cache hit rates, p50 turn duration, and canonical git worktree rollups.</p>
    </div>
    <div class="br-feature-card">
      <div class="br-feature-icon" aria-hidden="true">
        <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="11" width="18" height="11" rx="2"/><path d="M7 11V7a5 5 0 0 1 10 0v4"/></svg>
      </div>
      <h3>Private, local-first &amp; clean</h3>
      <p>OS keyring storage by default, zero telemetry, optional daily AWS spend tracking, and a <code>--no-default-features</code> build without the updater.</p>
    </div>
  </div>
</section>

<section class="br-section">
  <span class="br-kicker">Zero-Config Auto-Discovery</span>
  <h2>Every harness in your stack, out of the box</h2>
  <p class="br-lead">
    Burnrate discovers installed CLIs, local transcripts, AWS profiles, and API key environment variables automatically across macOS and Linux.
  </p>
  <ProviderMatrix />
</section>

<section class="br-section br-install-section">
  <span class="br-kicker">macOS &amp; Linux</span>
  <h2>Install Burnrate</h2>
  <p class="br-lead">
    Download the universal macOS <code>.dmg</code> or Linux <code>x86_64</code> tarball from
    <a href="https://github.com/jamesbrink/burnrate/releases/latest">GitHub Releases</a>,
    or install from source via Cargo or Nix.
  </p>

  <div class="br-install-wrap">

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

  </div>

  <div class="br-install-foot">

Need Linux builds, Cargo troubleshooting (including macOS `-liconv`), or CLI diagnostics? See the [installation guide](/guide/installation) and [troubleshooting](/guide/troubleshooting).

  </div>
</section>
