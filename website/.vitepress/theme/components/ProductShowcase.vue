<script setup lang="ts">
import { computed, ref } from 'vue'
import AppScreen from './AppScreen.vue'

const screens = [
  ['overview', 'Overview', 'Compare your remaining quota with your recent usage. Warnings point to the accounts that need attention.'],
  ['resets', 'Resets', 'Plan around the next reset for each account. Codex also shows banked resets when the provider reports them.'],
  ['insights', 'Insights', 'Drag across the chart to narrow the dates. Compare sessions, token counts and estimated API equivalents by provider.'],
  ['project', 'Projects', 'See which models and worktrees account for a project’s usage, including input, output and cached tokens.'],
  ['model', 'Models', 'Open a model to see where you used it. Keep the current project selected or compare across all projects.'],
  ['accounts', 'Accounts', 'Review connections, refresh schedules and warning details for personal and work accounts.'],
  ['picker', 'Add account', 'Choose a quota provider, cloud account or local coding tool. Use Detect local to find existing connections.'],
  ['quota', 'Quotas', 'Compare short and weekly limits for one account, including its plan and the time left until each reset.'],
  ['settings', 'Settings', 'Choose light or dark mode, change startup behavior and decide when Burnrate should notify you.'],
] as const

const index = ref(0)
const current = computed(() => screens[index.value])
const tabs = ref<HTMLButtonElement[]>([])
const viewer = ref<HTMLDialogElement>()
function move(event: KeyboardEvent, focusTab = false) {
  if (event.altKey || event.metaKey || event.ctrlKey) return
  const last = screens.length - 1
  const next: Record<string, number> = {
    ArrowRight: (index.value + 1) % screens.length,
    ArrowLeft: (index.value + last) % screens.length,
    Home: 0, End: last,
  }
  if (!(event.key in next)) return
  event.preventDefault()
  index.value = next[event.key]
  if (focusTab) tabs.value[index.value].focus({ preventScroll: true })
}
</script>

<template>
  <section id="product-tour" class="tour wrap">
    <div class="tour-intro">
      <h2>Inside Burnrate</h2>
      <p>Design preview with sample data. The current release looks different.</p>
    </div>
    <div class="view-tabs" role="tablist" aria-label="Explore the dashboard" @keydown="move($event, true)">
      <button v-for="([id, title], i) in screens" :key="id" ref="tabs" :id="'tab-' + id" role="tab" type="button"
              :tabindex="i === index ? 0 : -1" aria-controls="tour-panel" :aria-selected="i === index" @click="index = i">{{ title }}</button>
    </div>
    <div id="tour-panel" role="tabpanel" :aria-labelledby="'tab-' + current[0]">
      <button class="open-screen" type="button" :aria-label="'Enlarge ' + current[1] + ' screenshot'" @click="viewer?.showModal()">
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
      <div class="full-image" :key="current[0]" tabindex="0" role="region" aria-label="Scroll screenshot" @keydown.stop><AppScreen :name="current[0]" :alt="current[2]" /></div>
    </dialog>
  </section>
</template>
