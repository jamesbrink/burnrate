<script setup lang="ts">
import { computed, ref } from 'vue'
import AppScreen from './AppScreen.vue'

const screens = [
  ['release', 'Current release', 'The stable download includes this dashboard with quota cards, credit balances and per-account refresh controls.'],
  ['overview', 'Overview', 'Compare your remaining quota with your recent usage. Warnings point to the accounts that need attention.'],
  ['resets', 'Resets', 'Plan around the next reset for each account. Codex also shows banked resets when the provider reports them.'],
  ['insights', 'Insights', 'In the preview app, drag across the chart to narrow the dates. Compare sessions, token counts and estimated API equivalents by provider.'],
  ['project', 'Projects', 'See which models and worktrees account for a project’s usage, including input, output and cached tokens.'],
  ['model', 'Models', 'Open a model to see where you used it. Keep the current project selected or compare across all projects.'],
  ['accounts', 'Accounts', 'Review connections, refresh schedules and warning details for personal and work accounts.'],
  ['picker', 'Add account', 'Choose a quota provider, cloud account or local coding tool. Use Detect local to find existing connections.'],
  ['quota', 'Quotas', 'Compare short and weekly limits for one account, including its plan and the time left until each reset.'],
  ['settings', 'Settings', 'Choose light or dark mode, change startup behavior and decide when Burnrate should notify you.'],
] as const

const index = ref(0)
defineExpose({ showRelease: () => { index.value = 0 } })
const current = computed(() => screens[index.value])
const tabs = ref<HTMLButtonElement[]>([])
const viewer = ref<HTMLDialogElement>()
function move(event: KeyboardEvent, focusTab = false) {
  if (event.altKey || event.metaKey || event.ctrlKey) return
  const last = screens.length - 1
  const first = focusTab ? 1 : 0
  const next: Record<string, number> = {
    ArrowRight: index.value === last ? first : index.value + 1,
    ArrowLeft: index.value === first ? last : index.value - 1,
    Home: first, End: last,
  }
  if (!(event.key in next)) return
  event.preventDefault()
  index.value = next[event.key]
  if (focusTab) tabs.value[index.value - 1].focus({ preventScroll: true })
}
</script>

<template>
  <section id="product-tour" class="tour wrap">
    <div class="tour-intro">
      <h2>Inside Burnrate</h2>
      <p>{{ index === 0 ? "Stable download · Sample accounts" : "Design preview · Sample accounts · Available from source" }}</p>
    </div>
    <div class="view-tabs editions" role="group" aria-label="Dashboard version">
      <button type="button" :aria-pressed="index === 0" @click="index = 0">Current release</button>
      <button type="button" :aria-pressed="index > 0" @click="index ||= 1">Design preview</button>
    </div>
    <div v-if="index > 0" class="view-tabs" role="tablist" aria-label="Explore the dashboard" @keydown="move($event, true)">
      <button v-for="([id, title], i) in screens.slice(1)" :key="id" ref="tabs" :id="'tab-' + id" role="tab" type="button"
              :tabindex="i + 1 === index ? 0 : -1" aria-controls="tour-panel" :aria-selected="i + 1 === index" @click="index = i + 1">{{ title }}</button>
    </div>
    <div id="tour-panel" :role="index ? 'tabpanel' : undefined" :aria-labelledby="index ? 'tab-' + current[0] : undefined">
      <button class="open-screen" :data-screen="current[0]" type="button" :aria-label="'Enlarge ' + current[1] + ' screenshot'" @click="viewer?.showModal()">
        <AppScreen :name="current[0]" :alt="current[2]" />
        <svg class="enlarge" width="34" height="34" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" aria-hidden="true">
          <path d="M4 10V4h6m4 0h6v6m0 4v6h-6m-4 0H4v-6" />
        </svg>
      </button>
      <p class="caption" aria-live="polite">{{ current[2] }}</p>
    </div>
    <dialog ref="viewer" aria-label="Full-size screenshot" @keydown="move($event)" @click.self="viewer?.close()">
      <div class="viewer-controls">
        <button type="button" aria-label="Previous screenshot" @click="index = (index + screens.length - 1) % screens.length">‹</button>
        <strong aria-live="polite">{{ current[1] }}</strong>
        <button type="button" aria-label="Next screenshot" @click="index = (index + 1) % screens.length">›</button>
        <button type="button" autofocus aria-label="Close screenshot" @click="viewer?.close()">×</button>
      </div>
      <p class="pan-hint">Swipe sideways to see the full dashboard</p>
      <div class="full-image" :key="current[0]" tabindex="0" role="region" aria-label="Scroll screenshot" @keydown.stop><AppScreen :name="current[0]" :alt="current[2]" /></div>
    </dialog>
  </section>
</template>
