<script setup lang="ts">
import { ref } from 'vue'
import { withBase } from 'vitepress'
import AppScreen from './AppScreen.vue'

const open = ref(true)
</script>

<template>
  <div class="menu-scene" @keydown.esc="open = false">
    <div class="statusbar">
      <button type="button" :aria-expanded="open" aria-controls="tray-preview" aria-label="Toggle menu bar preview" @click="open = !open">
        <span :style="{ maskImage: 'url(' + withBase('/flame.png') + ')' }"></span>
      </button>
      <svg aria-hidden="true" width="57" height="18" viewBox="0 0 57 18" fill="none" stroke="currentColor" stroke-width="1.5">
        <rect x="2" y="4" width="20" height="10" rx="2.5"/><rect x="4" y="6" width="14" height="6" rx="1" stroke="none" fill="currentColor"/>
        <path d="M24 7v4 M35 6q10-8 20 0 M38 9q7-6 14 0 M41 12q4-4 8 0 M44 15q1-1 2 0" stroke-width="2.4"/>
      </svg>
    </div>
    <Transition name="drop">
      <div id="tray-preview" v-show="open" class="menu-capture">
        <AppScreen eager name="tray" alt="Burnrate menu showing quota use and time to reset for Claude Code, Codex and Antigravity, plus balances and local estimates." />
        <a href="#product-tour" aria-label="Open the dashboard tour"></a>
      </div>
    </Transition>
    <button v-if="!open" class="show-tray" type="button" @click="open = true">Show menu bar preview</button>
  </div>
</template>
