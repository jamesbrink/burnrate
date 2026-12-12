<script setup lang="ts">
import { computed, ref } from "vue";
import { withBase } from "vitepress";
import ProviderIcon from "./ProviderIcon.vue";

const logoUrl = withBase("/logo.svg");

interface HudRow {
  id: string;
  slug: string;
  fullColor?: boolean;
  name: string;
  badge?: string;
  accent: string;
  summary: string;
  usedPct: number;
  status: "ok" | "warn";
  buckets: { label: string; value: string; usedPct: number; reset?: string; status: "ok" | "warn" }[];
  localLine?: string;
}

const expandedId = ref<string | null>("claude");
const refreshedAgo = ref("1m ago");
const isRefreshing = ref(false);

const rows: HudRow[] = [
  {
    id: "claude",
    slug: "claude-code",
    fullColor: true,
    name: "Claude Code",
    badge: "Max 20x",
    accent: "#d97757",
    summary: "5h 76% left",
    usedPct: 24,
    status: "ok",
    buckets: [
      { label: "5-hour window", value: "76% left", usedPct: 24, reset: "Resets in 3h 41m", status: "ok" },
      { label: "Weekly quota", value: "59% left", usedPct: 41, reset: "Resets in 4d 10h", status: "ok" },
    ],
    localLine: "Today $11.20 · Month $248.40 · 92% cache hit",
  },
  {
    id: "codex",
    slug: "codex",
    name: "OpenAI Codex",
    badge: "Pro",
    accent: "#10b981",
    summary: "Wk 69% left",
    usedPct: 31,
    status: "ok",
    buckets: [
      { label: "Weekly limit", value: "69% left", usedPct: 31, reset: "Resets in 5d 8h", status: "ok" },
    ],
    localLine: "Today $4.60 · Month $112.10 · p50 19s",
  },
  {
    id: "antigravity",
    slug: "antigravity",
    fullColor: true,
    name: "Antigravity",
    badge: "Ultra",
    accent: "#76b9ff",
    summary: "Wk 62% left",
    usedPct: 38,
    status: "ok",
    buckets: [
      { label: "Gemini · Weekly", value: "62% left", usedPct: 38, reset: "Resets in 5d 20h", status: "ok" },
      { label: "Claude / GPT · Weekly", value: "88% left", usedPct: 12, reset: "Resets in 3h 59m", status: "ok" },
    ],
    localLine: "Today $2.60 · Month $52.10 · 18 sessions",
  },
  {
    id: "openrouter",
    slug: "openrouter",
    name: "OpenRouter",
    accent: "#a78bfa",
    summary: "$121 / $150",
    usedPct: 81,
    status: "warn",
    buckets: [
      { label: "Prepaid credits", value: "$121.40 / $150.00 spent", usedPct: 81, status: "warn" },
    ],
  },
  {
    id: "aws",
    slug: "aws",
    name: "AWS",
    accent: "#ffb84d",
    summary: "$86 / $250",
    usedPct: 34,
    status: "ok",
    buckets: [
      { label: "Month-to-date spend", value: "$86.20 / $250.00", usedPct: 34, status: "ok" },
    ],
    localLine: "Bedrock $41.80 · EC2 $28.10 · S3 $16.30",
  },
];

const warnCount = computed(() => rows.filter((r) => r.status === "warn").length);

function toggleRow(id: string) {
  expandedId.value = expandedId.value === id ? null : id;
}

function triggerRefresh() {
  if (isRefreshing.value) return;
  isRefreshing.value = true;
  refreshedAgo.value = "Refreshing…";
  window.setTimeout(() => {
    isRefreshing.value = false;
    refreshedAgo.value = "Just now";
  }, 450);
}

function jumpToTour() {
  const el = document.getElementById("product-tour");
  if (el) {
    el.scrollIntoView({ behavior: "smooth", block: "start" });
  }
}
</script>

<template>
  <div class="br-hero-stage" role="region" aria-label="Interactive Burnrate menu-bar Quick HUD demo">
    <div class="br-hero-glow-clip" aria-hidden="true">
      <div class="br-hero-glow"></div>
    </div>

    <!-- Floating Quick HUD Popover -->
    <div class="br-hud-card">
      <div class="br-hud-header">
        <div class="br-hud-brand">
          <img :src="logoUrl" alt="" width="18" height="18" class="br-hud-logo" />
          <span class="br-hud-title">Burnrate</span>
          <span class="br-hud-chip warn">{{ warnCount }} Low</span>
          <span class="br-hud-ago">{{ refreshedAgo }}</span>
        </div>
        <div class="br-hud-actions">
          <button
            type="button"
            class="br-hud-btn"
            :disabled="isRefreshing"
            @click="triggerRefresh"
          >
            Refresh
          </button>
          <button type="button" class="br-hud-btn" @click="jumpToTour">Dashboard</button>
        </div>
      </div>

      <div class="br-hud-burn">
        <div class="br-hud-kpi">
          <span class="br-hud-kpi-label">Today</span>
          <span class="br-hud-kpi-val ember">$18.40</span>
        </div>
        <div class="br-hud-kpi">
          <span class="br-hud-kpi-label">This Month</span>
          <span class="br-hud-kpi-val">$412.60</span>
        </div>
        <div class="br-hud-kpi">
          <span class="br-hud-kpi-label">Projected / mo</span>
          <span class="br-hud-kpi-val accent">~$1,180</span>
        </div>
      </div>

      <div class="br-hud-list">
        <div
          v-for="row in rows"
          :key="row.id"
          :class="['br-hud-item', { expanded: expandedId === row.id }]"
        >
          <button
            type="button"
            class="br-hud-row"
            :aria-expanded="expandedId === row.id"
            :aria-controls="'hud-drawer-' + row.id"
            @click="toggleRow(row.id)"
          >
            <div class="br-hud-row-left">
              <ProviderIcon :slug="row.slug" :accent="row.accent" :full-color="row.fullColor" :size="24" />
              <span class="br-hud-name">{{ row.name }}</span>
              <span v-if="row.badge" class="br-hud-plan">{{ row.badge }}</span>
            </div>
            <div class="br-hud-row-right">
              <span class="br-hud-mini-track" aria-hidden="true">
                <span
                  :class="['br-hud-mini-fill', row.status]"
                  :style="{ width: row.usedPct + '%' }"
                ></span>
              </span>
              <span :class="['br-hud-summary', { warn: row.status === 'warn' }]">
                {{ row.summary }}
              </span>
              <span :class="['br-hud-dot', row.status]" aria-hidden="true"></span>
              <svg
                :class="['br-hud-chevron-svg', { open: expandedId === row.id }]"
                width="14"
                height="14"
                viewBox="0 0 16 16"
                fill="none"
                stroke="currentColor"
                stroke-width="2"
                stroke-linecap="round"
                stroke-linejoin="round"
                aria-hidden="true"
              >
                <path d="M6 4l4 4-4 4" />
              </svg>
            </div>
          </button>

          <div v-if="expandedId === row.id" :id="'hud-drawer-' + row.id" class="br-hud-drawer">
            <div v-for="b in row.buckets" :key="b.label" class="br-hud-bucket">
              <div class="br-hud-bucket-top">
                <span class="br-hud-bucket-label">{{ b.label }}</span>
                <span :class="['br-hud-bucket-val', b.status]">{{ b.value }}</span>
              </div>
              <div class="br-hud-bar-track">
                <div :class="['br-hud-bar-fill', b.status]" :style="{ width: b.usedPct + '%' }"></div>
              </div>
              <div v-if="b.reset" class="br-hud-bucket-reset">{{ b.reset }}</div>
            </div>
            <div v-if="row.localLine" class="br-hud-local-line">{{ row.localLine }}</div>
          </div>
        </div>
      </div>

      <div class="br-hud-hint">Interactive demo · sample data · click any row to expand</div>
    </div>
  </div>
</template>
