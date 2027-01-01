<script setup lang="ts">
import { computed, ref } from "vue";
import { withBase } from "vitepress";
import ProviderIcon from "./ProviderIcon.vue";

type Category = "all" | "sub" | "cloud" | "local";

interface ProviderItem {
  name: string;
  slug: string;
  accent: string;
  fullColor?: boolean;
  cat: Exclude<Category, "all">;
  detail: string;
  docPath: string;
}

const activeCat = ref<Category>("all");
const showAllMobile = ref(false);

const providers: ProviderItem[] = [
  { name: "Claude Code", slug: "claude-code", accent: "#d97757", fullColor: true, cat: "sub", detail: "Five-hour and weekly limits across accounts", docPath: "/providers/claude-code" },
  { name: "OpenAI Codex", slug: "codex", accent: "#10b981", cat: "sub", detail: "Plan limits, reset times and multiple accounts", docPath: "/providers/codex" },
  { name: "Antigravity", slug: "antigravity", accent: "#76b9ff", fullColor: true, cat: "sub", detail: "Gemini and third-party model quotas", docPath: "/providers/antigravity" },
  { name: "GitHub Copilot", slug: "copilot", accent: "#818cf8", cat: "sub", detail: "Billing API or local CLI session estimate", docPath: "/providers/github-copilot" },
  { name: "Nous Portal", slug: "nous", accent: "#e879f9", cat: "sub", detail: "Read-only Hermes subscription & top-up credits", docPath: "/providers/nous-portal" },
  { name: "AWS Cost Explorer", slug: "aws", accent: "#ffb84d", cat: "cloud", detail: "Month-to-date spend, service buckets & budgets", docPath: "/providers/aws" },
  { name: "OpenRouter", slug: "openrouter", accent: "#a78bfa", cat: "cloud", detail: "Prepaid credit balance & threshold alerts", docPath: "/providers/openrouter" },
  { name: "Runpod", slug: "runpod", accent: "#c084fc", cat: "cloud", detail: "Credit balance, hourly spend and active GPUs", docPath: "/providers/runpod" },
  { name: "DeepSeek", slug: "deepseek", accent: "#60a5fa", fullColor: true, cat: "cloud", detail: "Promotional and purchased credits", docPath: "/providers/api-accounts#deepseek" },
  { name: "Anthropic API", slug: "anthropic-api", accent: "#f09472", cat: "cloud", detail: "Monthly organization costs and budgets", docPath: "/providers/api-accounts#anthropic-api" },
  { name: "OpenAI API", slug: "openai-api", accent: "#34d399", cat: "cloud", detail: "Monthly organization costs and budgets", docPath: "/providers/api-accounts#openai-api" },
  { name: "Gemini CLI", slug: "gemini-cli", accent: "#60a5fa", fullColor: true, cat: "local", detail: "Auto-discovered local spend & monthly budget", docPath: "/providers/local-tools#gemini-cli" },
  { name: "Pi", slug: "pi", accent: "#fb923c", cat: "local", detail: "Local sessions & API-equivalent pace", docPath: "/providers/local-tools#pi" },
  { name: "OMP", slug: "omp", accent: "#f472b6", cat: "local", detail: "Oh My Pi session metering & models", docPath: "/providers/local-tools#omp" },
  { name: "OpenCode", slug: "opencode", accent: "#4ade80", cat: "local", detail: "Local session history and token counts", docPath: "/providers/local-tools#opencode" },
  { name: "Cline", slug: "cline", accent: "#38bdf8", cat: "local", detail: "Local session logs & token breakdown", docPath: "/providers/local-tools#cline" },
  { name: "Roo Code", slug: "roo-code", accent: "#fb7185", cat: "local", detail: "VS Code globalStorage session metering", docPath: "/providers/local-tools#roo-code" },
  { name: "OpenClaw", slug: "openclaw", accent: "#f97316", fullColor: true, cat: "local", detail: "Agent transcript indexing & budgets", docPath: "/providers/local-tools#openclaw" },
];

const filtered = computed(() =>
  activeCat.value === "all"
    ? providers
    : providers.filter((p) => p.cat === activeCat.value)
);

const extraScriber = [
  "Cursor",
  "Goose",
  "Zed",
  "Kilo Code",
  "Factory Droid",
  "Kiro",
  "Mistral Vibe",
  "Crush",
  "OpenHands",
  "Qwen Code",
  "Continue",
  "Aider",
];

function setCat(cat: Category) {
  activeCat.value = cat;
  if (cat !== "all") showAllMobile.value = true;
}
</script>

<template>
  <div class="br-matrix">
    <div class="br-matrix-filters" role="group" aria-label="Filter providers by category">
      <button
        type="button"
        :aria-pressed="activeCat === 'all'"
        :class="['br-filter-btn', { active: activeCat === 'all' }]"
        @click="setCat('all')"
      >
        All <span class="count">18</span>
      </button>
      <button
        type="button"
        :aria-pressed="activeCat === 'sub'"
        :class="['br-filter-btn sub', { active: activeCat === 'sub' }]"
        @click="setCat('sub')"
      >
        <span class="dot" aria-hidden="true"></span>Quotas <span class="count">5</span>
      </button>
      <button
        type="button"
        :aria-pressed="activeCat === 'cloud'"
        :class="['br-filter-btn cloud', { active: activeCat === 'cloud' }]"
        @click="setCat('cloud')"
      >
        <span class="dot" aria-hidden="true"></span>Cloud &amp; APIs <span class="count">6</span>
      </button>
      <button
        type="button"
        :aria-pressed="activeCat === 'local'"
        :class="['br-filter-btn local', { active: activeCat === 'local' }]"
        @click="setCat('local')"
      >
        <span class="dot" aria-hidden="true"></span>Local <span class="count">7</span>
      </button>
    </div>

    <div :class="['br-provider-cards', { 'mobile-collapsed': activeCat === 'all' && !showAllMobile }]">
      <a
        v-for="(p, idx) in filtered"
        :key="p.name"
        :href="withBase(p.docPath)"
        :class="[
          'br-pcard',
          p.cat,
          { 'mobile-extra': idx >= 8 },
        ]"
      >
        <div class="br-pcard-top">
          <ProviderIcon :slug="p.slug" :accent="p.accent" :full-color="p.fullColor" :size="24" />
          <strong>{{ p.name }}</strong>
          <span class="br-pcard-arrow" aria-hidden="true">→</span>
        </div>
        <span class="br-pcard-detail">{{ p.detail }}</span>
      </a>
    </div>

    <div v-if="activeCat === 'all'" class="br-mobile-more-wrap">
      <button
        type="button"
        class="br-mobile-more-btn"
        :aria-expanded="showAllMobile"
        @click="showAllMobile = !showAllMobile"
      >
        {{ showAllMobile ? "Show fewer providers" : "Show all 18 providers" }}
      </button>
    </div>

    <div class="br-extra-bar">
      <span class="br-extra-label">Scriber, Burnrate’s local session indexer, also supports</span>
      <div class="br-extra-list">
        <span v-for="name in extraScriber" :key="name" class="br-extra-chip">{{ name }}</span>
      </div>
    </div>
  </div>
</template>
