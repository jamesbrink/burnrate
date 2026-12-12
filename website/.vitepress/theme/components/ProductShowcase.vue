<script setup lang="ts">
import { computed, nextTick, ref } from "vue";
import { withBase } from "vitepress";
import ProviderIcon from "./ProviderIcon.vue";

const logoUrl = withBase("/logo.svg");

type TourTab = "dashboard" | "insights" | "accounts" | "alerts";

const activeTab = ref<TourTab>("dashboard");
const tabRefs = ref<Record<string, HTMLButtonElement | null>>({});

const tabs: { id: TourTab; label: string; tag: string }[] = [
  { id: "dashboard", label: "Dashboard", tag: "⌘1" },
  { id: "insights", label: "Local Insights", tag: "⌘2" },
  { id: "accounts", label: "Multi-Account", tag: "⌘3" },
  { id: "alerts", label: "Smart Alerts", tag: "Native" },
];

function selectTab(id: TourTab, moveFocus = false) {
  activeTab.value = id;
  if (moveFocus) {
    nextTick(() => tabRefs.value[id]?.focus());
  }
}

function onTabKeydown(e: KeyboardEvent, idx: number) {
  let nextIdx: number | null = null;
  if (e.key === "ArrowRight") nextIdx = (idx + 1) % tabs.length;
  else if (e.key === "ArrowLeft") nextIdx = (idx - 1 + tabs.length) % tabs.length;
  else if (e.key === "Home") nextIdx = 0;
  else if (e.key === "End") nextIdx = tabs.length - 1;
  if (nextIdx !== null) {
    e.preventDefault();
    selectTab(tabs[nextIdx].id, true);
  }
}

// Interactive 14-day insights bar chart data (illustrative sample)
const dailyBars = [
  { date: "Dec 1", usd: 14.2, sessions: 3, pct: 28 },
  { date: "Dec 2", usd: 26.8, sessions: 5, pct: 52 },
  { date: "Dec 3", usd: 19.4, sessions: 4, pct: 38 },
  { date: "Dec 4", usd: 34.1, sessions: 6, pct: 67 },
  { date: "Dec 5", usd: 29.5, sessions: 5, pct: 58 },
  { date: "Dec 6", usd: 11.8, sessions: 2, pct: 23 },
  { date: "Dec 7", usd: 18.6, sessions: 3, pct: 36 },
  { date: "Dec 8", usd: 42.3, sessions: 7, pct: 83 },
  { date: "Dec 9", usd: 46.0, sessions: 8, pct: 90 },
  { date: "Dec 10", usd: 31.2, sessions: 6, pct: 61 },
  { date: "Dec 11", usd: 48.9, sessions: 9, pct: 96 },
  { date: "Dec 12", usd: 38.4, sessions: 7, pct: 75 },
  { date: "Dec 13", usd: 51.0, sessions: 9, pct: 100 },
  { date: "Dec 14", usd: 27.6, sessions: 5, pct: 54 },
];
const selectedDayIdx = ref(12);
const selectedDay = computed(() => dailyBars[selectedDayIdx.value]);

function stepDay(delta: number) {
  const next = selectedDayIdx.value + delta;
  if (next >= 0 && next < dailyBars.length) {
    selectedDayIdx.value = next;
  }
}

// Interactive Multi-Account auth method switcher
type AuthMethod = "oauth" | "device" | "token" | "api";
const authMethod = ref<AuthMethod>("oauth");

const authOptions: {
  id: AuthMethod;
  label: string;
  headline: string;
  summary: string;
  command: string;
  accounts: { slug: string; accent: string; fullColor?: boolean; name: string; detail: string; status: string }[];
}[] = [
  {
    id: "oauth",
    label: "Browser OAuth",
    headline: "Isolated per-account sign-in for Claude Code & Codex",
    summary: "Keep your primary ~/.claude or ~/.codex untouched while adding extra work or client accounts in isolated directories with automatic token refresh.",
    command: "Accounts → + Add Account → Sign in with browser",
    accounts: [
      { slug: "claude-code", accent: "#d97757", fullColor: true, name: "Claude Personal", detail: "~/.claude · Auto-detected", status: "5h 76% left" },
      { slug: "claude-code", accent: "#d97757", fullColor: true, name: "Claude Work", detail: "Isolated dir · Auto-refreshing", status: "5h 91% left" },
    ],
  },
  {
    id: "device",
    label: "Device Auth",
    headline: "Headless & secondary sign-in via Codex --device-auth",
    summary: "Sign in extra OpenAI Codex accounts with a one-click device code — no browser hijacking or session clashes.",
    command: "codex login --device-auth",
    accounts: [
      { slug: "codex", accent: "#10b981", name: "Codex Personal", detail: "~/.codex · JWT email decoded", status: "Wk 69% left" },
      { slug: "codex", accent: "#10b981", name: "Codex Team", detail: "Isolated dir · Device auth", status: "Wk 84% left" },
    ],
  },
  {
    id: "token",
    label: "Long-Lived Tokens",
    headline: "Paste claude setup-token or monitor Antigravity directly",
    summary: "Drop in a long-lived sk-ant-oat01-... token for zero-maintenance Claude tracking, or let Burnrate auto-discover your active Antigravity CLI login.",
    command: "claude setup-token",
    accounts: [
      { slug: "claude-code", accent: "#d97757", fullColor: true, name: "Claude CI / Token", detail: "OS Keyring · Long-lived token", status: "Wk 88% left" },
      { slug: "antigravity", accent: "#76b9ff", fullColor: true, name: "Antigravity", detail: "agy CLI · Gemini + 3P buckets", status: "Wk 62% left" },
    ],
  },
  {
    id: "api",
    label: "API Keys & AWS",
    headline: "Prepaid API balances and AWS cloud spend alongside your harnesses",
    summary: "Auto-discover API keys from your environment or store them in the OS keyring — plus monitor AWS month-to-date spend from your ~/.aws profiles on a daily schedule.",
    command: "OPENROUTER_API_KEY / ~/.aws/config",
    accounts: [
      { slug: "openrouter", accent: "#a78bfa", name: "OpenRouter", detail: "OS Keyring · Prepaid credits", status: "$121 / $150" },
      { slug: "aws", accent: "#ffb84d", name: "AWS Prod", detail: "~/.aws profile · Daily check", status: "$86 / $250" },
    ],
  },
];

const activeAuth = computed(
  () => authOptions.find((a) => a.id === authMethod.value) ?? authOptions[0]
);

// Interactive alert threshold preview (matches src/ui/accounts_view.rs 50..=100 & src/notifications.rs)
const SAMPLE_FIVE_HOUR_USED = 82;
const fiveHourThreshold = ref(80);
const weeklyThreshold = ref(85);
const alertTriggered = computed(() => SAMPLE_FIVE_HOUR_USED >= fiveHourThreshold.value);
</script>

<template>
  <div class="br-tour">
    <!-- WAI-ARIA Tab strip -->
    <div class="br-tour-tabs" role="tablist" aria-label="Burnrate product views">
      <button
        v-for="(tab, idx) in tabs"
        :key="tab.id"
        :ref="(el) => (tabRefs[tab.id] = el as HTMLButtonElement | null)"
        :id="'tour-tab-' + tab.id"
        type="button"
        role="tab"
        :tabindex="activeTab === tab.id ? 0 : -1"
        :aria-selected="activeTab === tab.id"
        :aria-controls="'tour-panel-' + tab.id"
        :class="['br-tour-tab', { active: activeTab === tab.id }]"
        @click="selectTab(tab.id)"
        @keydown="onTabKeydown($event, idx)"
      >
        <span>{{ tab.label }}</span>
        <span class="br-tour-tab-tag" aria-hidden="true">{{ tab.tag }}</span>
      </button>
    </div>

    <!-- Framed native macOS window -->
    <div class="br-window">
      <div class="br-window-chrome">
        <div class="br-traffic-lights" aria-hidden="true">
          <span class="dot red"></span>
          <span class="dot yellow"></span>
          <span class="dot green"></span>
        </div>
        <div class="br-window-title">
          <img :src="logoUrl" alt="" width="15" height="15" />
          <span>Burnrate — {{ tabs.find((t) => t.id === activeTab)?.label }}</span>
        </div>
        <div class="br-window-pill">Native egui · wgpu</div>
      </div>

      <div
        class="br-window-body"
        role="tabpanel"
        :id="'tour-panel-' + activeTab"
        :aria-labelledby="'tour-tab-' + activeTab"
        tabindex="0"
      >
        <!-- TAB 1: DASHBOARD -->
        <div v-if="activeTab === 'dashboard'" class="br-panel">
          <div class="br-dash-kpis">
            <div class="br-kpi-box">
              <span class="label">Quota Health</span>
              <span class="val warn">1 Low Quota</span>
              <span class="sub">8 active accounts</span>
            </div>
            <div class="br-kpi-box">
              <span class="label">Local Burn Today</span>
              <span class="val ember">$18.40</span>
              <span class="sub">API-equiv · 6 sessions</span>
            </div>
            <div class="br-kpi-box">
              <span class="label">Local Burn MTD</span>
              <span class="val accent">$412.60</span>
              <span class="sub">~$1,180/mo projected</span>
            </div>
            <div class="br-kpi-box">
              <span class="label">Cloud Spend MTD</span>
              <span class="val ok">$86.20</span>
              <span class="sub">AWS · 34% of $250 budget</span>
            </div>
          </div>

          <div class="br-dash-cards">
            <div class="br-dash-card">
              <div class="br-dash-card-head">
                <div class="br-dash-card-id">
                  <span class="br-grip" aria-hidden="true">⋮⋮</span>
                  <ProviderIcon slug="claude-code" accent="#d97757" :full-color="true" :size="28" />
                  <div class="br-dash-card-text">
                    <div class="title">Claude Code <span class="plan">Max 20x</span></div>
                    <div class="meta">Isolated OAuth · auto-refreshing</div>
                  </div>
                </div>
                <span class="br-status-pill ok">Healthy</span>
              </div>
              <div class="br-meter-stack">
                <div class="br-meter-line">
                  <div class="top"><span>5-hour window</span><span>76% left</span></div>
                  <div class="track"><div class="fill ok" style="width: 24%"></div></div>
                  <div class="reset">Resets in 3h 41m</div>
                </div>
                <div class="br-meter-line">
                  <div class="top"><span>Weekly</span><span>59% left</span></div>
                  <div class="track"><div class="fill ok" style="width: 41%"></div></div>
                  <div class="reset">Resets in 4d 10h</div>
                </div>
              </div>
            </div>

            <div class="br-dash-card">
              <div class="br-dash-card-head">
                <div class="br-dash-card-id">
                  <span class="br-grip" aria-hidden="true">⋮⋮</span>
                  <ProviderIcon slug="codex" accent="#10b981" :size="28" />
                  <div class="br-dash-card-text">
                    <div class="title">OpenAI Codex <span class="plan">Pro</span></div>
                    <div class="meta">App-server stdio · device auth</div>
                  </div>
                </div>
                <span class="br-status-pill ok">Healthy</span>
              </div>
              <div class="br-meter-stack">
                <div class="br-meter-line">
                  <div class="top"><span>Weekly quota</span><span>69% left</span></div>
                  <div class="track"><div class="fill ok" style="width: 31%"></div></div>
                  <div class="reset">Resets in 5d 8h</div>
                </div>
              </div>
            </div>

            <div class="br-dash-card">
              <div class="br-dash-card-head">
                <div class="br-dash-card-id">
                  <span class="br-grip" aria-hidden="true">⋮⋮</span>
                  <ProviderIcon slug="antigravity" accent="#76b9ff" :full-color="true" :size="28" />
                  <div class="br-dash-card-text">
                    <div class="title">Antigravity <span class="plan">Ultra</span></div>
                    <div class="meta">Gemini &amp; 3P buckets + local logs</div>
                  </div>
                </div>
                <span class="br-status-pill ok">Healthy</span>
              </div>
              <div class="br-meter-stack">
                <div class="br-meter-line">
                  <div class="top"><span>Gemini · Weekly</span><span>62% left</span></div>
                  <div class="track"><div class="fill ok" style="width: 38%"></div></div>
                  <div class="reset">Resets in 5d 20h</div>
                </div>
              </div>
            </div>

            <div class="br-dash-card">
              <div class="br-dash-card-head">
                <div class="br-dash-card-id">
                  <span class="br-grip" aria-hidden="true">⋮⋮</span>
                  <ProviderIcon slug="openrouter" accent="#a78bfa" :size="28" />
                  <div class="br-dash-card-text">
                    <div class="title">OpenRouter</div>
                    <div class="meta">Prepaid credits · OS keyring</div>
                  </div>
                </div>
                <span class="br-status-pill warn">Warning</span>
              </div>
              <div class="br-meter-stack">
                <div class="br-meter-line">
                  <div class="top"><span>Credits consumed</span><span class="warn">$121.40 / $150</span></div>
                  <div class="track"><div class="fill warn" style="width: 81%"></div></div>
                  <div class="reset">Alert triggered at 80% threshold</div>
                </div>
              </div>
            </div>
          </div>
        </div>

        <!-- TAB 2: LOCAL INSIGHTS -->
        <div v-else-if="activeTab === 'insights'" class="br-panel">
          <div class="br-insights-head">
            <div>
              <div class="br-panel-title">14-Day Combined Local Burn</div>
              <div class="br-panel-sub">Powered by scriber 0.17 across 21 local session sources</div>
            </div>
            <div class="br-day-stepper">
              <button
                type="button"
                class="br-day-btn"
                :disabled="selectedDayIdx === 0"
                aria-label="Previous day"
                @click="stepDay(-1)"
              >
                ‹
              </button>
              <div class="br-chart-readout" aria-live="polite">
                <strong>{{ selectedDay.date }}</strong>
                <span>${{ selectedDay.usd.toFixed(2) }} · {{ selectedDay.sessions }} sessions</span>
              </div>
              <button
                type="button"
                class="br-day-btn"
                :disabled="selectedDayIdx === dailyBars.length - 1"
                aria-label="Next day"
                @click="stepDay(1)"
              >
                ›
              </button>
            </div>
          </div>

          <div class="br-chart-bars" role="group" aria-label="14-day daily local spend chart">
            <button
              v-for="(bar, i) in dailyBars"
              :key="bar.date"
              type="button"
              tabindex="-1"
              aria-hidden="true"
              :class="['br-bar-col', { active: selectedDayIdx === i }]"
              @mouseenter="selectedDayIdx = i"
              @click="selectedDayIdx = i"
            >
              <span class="br-bar-fill" :style="{ height: bar.pct + '%' }"></span>
            </button>
          </div>

          <div class="br-efficiency-bar">
            <div class="br-eff-stat"><span>Prompt Cache</span><strong>92% hit (2.3B read)</strong></div>
            <div class="br-eff-stat"><span>Median Turn (p50)</span><strong>24s</strong></div>
            <div class="br-eff-stat"><span>Files Edited</span><strong>362</strong></div>
            <div class="br-eff-stat"><span>PRs Linked</span><strong>46</strong></div>
          </div>

          <div class="br-insights-split">
            <div class="br-mini-card">
              <div class="br-mini-title">Top Projects (Worktrees Rolled Up)</div>
              <div class="br-list-row">
                <span class="mono">acme/core-engine <em class="wt">+3 wt</em></span>
                <span class="muted">$248.70 · 3 sources</span>
              </div>
              <div class="br-list-row">
                <span class="mono">acme/cli-tools <em class="wt">+1 wt</em></span>
                <span class="muted">$118.40 · 2 sources</span>
              </div>
              <div class="br-list-row">
                <span class="mono">acme/infra-nix</span>
                <span class="muted">$45.50 · 1 source</span>
              </div>
            </div>

            <div class="br-mini-card">
              <div class="br-mini-title">Normalized Cross-Harness Capabilities</div>
              <div class="br-cap-pills">
                <span class="br-cap">shell <strong>2.3K</strong></span>
                <span class="br-cap">read <strong>1.7K</strong></span>
                <span class="br-cap">edit <strong>1.6K</strong></span>
                <span class="br-cap">search <strong>920</strong></span>
                <span class="br-cap">mcp <strong>410</strong></span>
              </div>
              <p class="br-mini-note">
                Unifies Claude Code's <code>Bash</code>, Codex's <code>exec_command</code>, and Antigravity's
                <code>run_command</code> automatically.
              </p>
            </div>
          </div>
        </div>

        <!-- TAB 3: MULTI-ACCOUNT & AUTH -->
        <div v-else-if="activeTab === 'accounts'" class="br-panel">
          <div class="br-panel-title">Personal, Work &amp; Cloud Accounts — Side by Side</div>
          <div class="br-panel-sub">
            Auto-discovers what's already installed, and lets you add extra accounts with browser OAuth, device auth, long-lived tokens, API keys, or AWS profiles.
          </div>

          <fieldset class="br-auth-presets">
            <legend class="br-sr-only">Account authentication methods</legend>
            <label
              v-for="opt in authOptions"
              :key="opt.id"
              :class="['br-auth-btn', { active: authMethod === opt.id }]"
            >
              <input
                v-model="authMethod"
                type="radio"
                name="auth-method-demo"
                :value="opt.id"
                class="br-sr-only"
              />
              <span>{{ opt.label }}</span>
            </label>
          </fieldset>

          <div class="br-auth-banner" aria-live="polite">
            <div class="br-auth-banner-top">
              <strong>{{ activeAuth.headline }}</strong>
              <code class="br-auth-cmd">{{ activeAuth.command }}</code>
            </div>
            <p>{{ activeAuth.summary }}</p>
          </div>

          <div class="br-auth-rows">
            <div v-for="acc in activeAuth.accounts" :key="acc.name" class="br-auth-row">
              <div class="br-auth-row-left">
                <ProviderIcon
                  :slug="acc.slug"
                  :accent="acc.accent"
                  :full-color="acc.fullColor"
                  :size="28"
                />
                <div class="br-auth-row-text">
                  <strong>{{ acc.name }}</strong>
                  <span>{{ acc.detail }}</span>
                </div>
              </div>
              <span class="br-status-pill ok">{{ acc.status }}</span>
            </div>
          </div>
        </div>

        <!-- TAB 4: SMART ALERTS & PRIVACY -->
        <div v-else class="br-panel">
          <div :class="['br-macos-notif', { quiet: !alertTriggered }]" aria-live="polite">
            <img :src="logoUrl" alt="" width="34" height="34" class="br-notif-icon" />
            <div class="br-notif-copy">
              <div class="br-notif-top">
                <strong>{{ alertTriggered ? "Burnrate — Claude Code" : "Alerts Armed (No Alert Firing)" }}</strong>
                <span>{{ alertTriggered ? "now" : `≥ ${fiveHourThreshold}%` }}</span>
              </div>
              <div v-if="alertTriggered" class="br-notif-body">
                <strong>5-hour quota at {{ SAMPLE_FIVE_HOUR_USED }}%</strong> — crosses your {{ fiveHourThreshold }}% alert threshold. Click to open account details.
              </div>
              <div v-else class="br-notif-body">
                Sample Claude Code 5-hour usage is <strong>{{ SAMPLE_FIVE_HOUR_USED }}%</strong> — stays quiet until usage reaches <strong>{{ fiveHourThreshold }}%</strong>.
              </div>
            </div>
          </div>

          <div class="br-sliders-grid">
            <div class="br-slider-card">
              <div class="br-slider-head">
                <label for="demo-5h-slider">5-hour window alert (sample: {{ SAMPLE_FIVE_HOUR_USED }}% used)</label>
                <strong class="mono">≥ {{ fiveHourThreshold }}%</strong>
              </div>
              <input
                id="demo-5h-slider"
                v-model.number="fiveHourThreshold"
                type="range"
                min="50"
                max="100"
                step="5"
                class="br-range"
              />
              <span class="br-slider-sub">Drag above {{ SAMPLE_FIVE_HOUR_USED }}% to silence · 5% hysteresis + reset re-arm</span>
            </div>

            <div class="br-slider-card">
              <div class="br-slider-head">
                <label for="demo-wk-slider">Weekly quota alert</label>
                <strong class="mono">≥ {{ weeklyThreshold }}%</strong>
              </div>
              <input
                id="demo-wk-slider"
                v-model.number="weeklyThreshold"
                type="range"
                min="50"
                max="100"
                step="5"
                class="br-range"
              />
              <span class="br-slider-sub">Per-account, per-bucket rules + session-expired alerts</span>
            </div>
          </div>

          <div class="br-privacy-pills">
            <span class="br-priv-pill">Native UNUserNotificationCenter &amp; notify-send</span>
            <span class="br-priv-pill">Single-Vault OS Keyring</span>
            <span class="br-priv-pill">No Telemetry · Optional Update Check</span>
            <span class="br-priv-pill">--no-default-features Clean Build</span>
          </div>
        </div>
      </div>
    </div>

    <p class="br-demo-caption">Interactive demo · illustrative sample data</p>
  </div>
</template>
