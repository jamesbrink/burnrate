<script setup lang="ts">
import { ref } from 'vue'
import { withBase } from 'vitepress'
import HeroHudShowcase from './HeroHudShowcase.vue'
import ProductShowcase from './ProductShowcase.vue'
import ProviderMatrix from './ProviderMatrix.vue'

const downloads = 'https://github.com/jamesbrink/burnrate/releases/latest'
const installers = [
  ['Cargo', 'cargo install burnrate'],
  ['Nix', 'nix run github:jamesbrink/burnrate'],
]
const tour = ref<InstanceType<typeof ProductShowcase>>()
const selected = ref(0)
const result = ref('')
async function copyCommand() {
  const i = selected.value
  try {
    await navigator.clipboard.writeText(installers[i][1])
    if (i === selected.value) result.value = 'Copied'
  } catch {
    result.value = 'Select the command to copy'
  }
  setTimeout(() => { result.value = '' }, 2500)
}
</script>

<template>
  <main class="landing">
    <section class="hero">
      <svg class="signal" aria-hidden="true" viewBox="0 0 1600 740" preserveAspectRatio="none">
        <defs>
          <linearGradient id="ember">
            <stop stop-color="#ff7d46" stop-opacity=".1"/>
            <stop offset=".28" stop-color="#ff7049" stop-opacity=".4"/>
            <stop offset=".57" stop-color="#ff914e"/>
            <stop offset=".72" stop-color="#ffd776"/>
            <stop offset="1" stop-color="#ff613c"/>
          </linearGradient>
        </defs>
        <g fill="none" stroke="url(#ember)">
          <path v-for="n in 43" :key="n" :opacity="0.12 + .55 * Math.pow(1 - n / 44, 2)" :stroke-width="n === 1 ? 2 : 1"
                :d="`M-10 ${560 + n * 4} C230 ${800 - n * 3}, 390 ${523 + n * 6}, 623 ${605 + n * 2}
                S855 ${226 + n * 8}, 1000 ${327 + n * 5} S1310 ${488 - n * 9}, 1620 ${65 + n * 6}`"/>
        </g>
      </svg>
      <div class="wrap hero-grid">
        <div class="intro">
          <h1>Your AI usage,<br>at a glance.</h1>
          <p>Check quotas, see when limits reset and track API credits and cloud spend, right from your menu bar.</p>
          <div class="actions">
            <a class="primary" :href="downloads">
              <svg aria-hidden="true" width="19" height="19" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 3v12m-5-5 5 5 5-5M4 15v5h16v-5"/></svg>
              Download Burnrate
            </a>
            <a class="secondary" href="#product-tour">Explore the app</a>
          </div>
          <div class="platforms">macOS and Linux <span>·</span> Free and open source</div>
          <div class="preview-note">The menu shown is a design preview. <a href="#product-tour" @click="tour?.showRelease()">See the current release</a></div>
        </div>
        <HeroHudShowcase />
      </div>
    </section>

    <ProductShowcase ref="tour" />

    <section id="providers" class="directory">
      <div class="wrap">
        <h2>18 providers in one place</h2>
        <p class="lead">Connect subscriptions and billing accounts, or use the session history already on your machine.</p>
        <ProviderMatrix />
      </div>
    </section>

    <section class="wrap installation" id="install">
      <div>
        <h2>Install Burnrate</h2>
        <p class="lead">Download a native build for macOS or Linux, or use Cargo or Nix from your terminal.</p>
        <div class="actions">
          <a class="primary" :href="downloads">Get the latest release</a>
          <a class="guide-link" :href="withBase('/guide/installation')">Installation guide</a>
        </div>
      </div>
      <div class="command">
        <div class="installer" role="group" aria-label="Install method">
          <button v-for="([name], i) in installers" :key="name" :aria-pressed="selected === i"
            type="button" @click="selected = i; result = ''">{{ name }}</button>
          <button type="button" aria-live="polite" @click="copyCommand">{{ result || 'Copy' }}</button>
        </div>
        <code>{{ installers[selected][1] }}</code>
      </div>
    </section>
  </main>
</template>
