---
layout: home

hero:
  name: Burnrate
  text: Know your burn before it knows you.
  tagline: >-
    A pure-Rust egui menu-bar monitor for 18 providers across subscriptions, APIs, cloud billing, and local harnesses — plus 21-source local insights.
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
  <h2>Every quota, insight, and guardrail — one native window</h2>
  <p class="br-lead">
    Stop tab-cycling through billing consoles. Explore how Burnrate unifies live quotas, local session spend, AWS cost guardrails, and native alerts.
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
      <p>Subscriptions, direct APIs, AWS billing, and local harnesses aligned on one usage-consumed scale.</p>
    </div>
    <div class="br-feature-card">
      <div class="br-feature-icon" aria-hidden="true">
        <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4" width="18" height="14" rx="3"/><path d="M8 20h8"/><path d="M12 18v2"/><path d="M7 9h4m-4 3h10"/></svg>
      </div>
      <h3>Pure Rust + egui native speed</h3>
      <p>GPU-rendered with wgpu, non-activating Quick HUD over fullscreen apps, and optional Hide Dock icon mode.</p>
    </div>
    <div class="br-feature-card">
      <div class="br-feature-icon" aria-hidden="true">
        <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10Z"/><path d="m9 12 2 2 4-4"/></svg>
      </div>
      <h3>Cost-safe AWS guardrails</h3>
      <p>Manual-only default, persistent SQLite snapshot cache, live schedule estimator, and atomic per-page monthly cap.</p>
    </div>
    <div class="br-feature-card">
      <div class="br-feature-icon" aria-hidden="true">
        <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M18 8A6 6 0 0 0 6 8c0 7-3 9-3 9h18s-3-2-3-9"/><path d="M13.73 21a2 2 0 0 1-3.46 0"/></svg>
      </div>
      <h3>Smart per-quota alerts</h3>
      <p>Per-account, per-bucket sliders with reset-window deduplication and native macOS / Linux click-to-open alerts.</p>
    </div>
    <div class="br-feature-card">
      <div class="br-feature-icon" aria-hidden="true">
        <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 3v18h18"/><rect x="7" y="12" width="3" height="6" rx="1"/><rect x="12" y="8" width="3" height="10" rx="1"/><rect x="17" y="5" width="3" height="13" rx="1"/></svg>
      </div>
      <h3>21-source Local Insights</h3>
      <p>Powered by scriber 0.17 — 14-day burn charts, prompt-cache hit rates, p50 turn duration, and git worktree rollups.</p>
    </div>
    <div class="br-feature-card">
      <div class="br-feature-icon" aria-hidden="true">
        <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="11" width="18" height="11" rx="2"/><path d="M7 11V7a5 5 0 0 1 10 0v4"/></svg>
      </div>
      <h3>Private, local-first &amp; clean</h3>
      <p>OS keyring storage by default, isolated multi-account CLI dirs, no telemetry, and a <code>--no-default-features</code> build without the updater.</p>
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
