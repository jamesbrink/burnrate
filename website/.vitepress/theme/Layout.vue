<script setup lang="ts">
import { onMounted, watch } from "vue";
import { useRoute } from "vitepress";
import DefaultTheme from "vitepress/theme-without-fonts";
import HeroHudShowcase from "./components/HeroHudShowcase.vue";

const { Layout } = DefaultTheme;
const route = useRoute();

function syncCopyrightYear() {
  if (typeof document === "undefined") return;
  const year = String(new Date().getFullYear());
  document.querySelectorAll("[data-current-year]").forEach((el) => {
    if (el.textContent !== year) {
      el.textContent = year;
    }
  });
}

onMounted(syncCopyrightYear);
watch(() => route.path, () => {
  requestAnimationFrame(syncCopyrightYear);
});
</script>

<template>
  <Layout>
    <template #home-hero-image>
      <HeroHudShowcase />
    </template>
    <template #home-hero-after>
      <div class="br-proof-outer">
        <div class="br-proof-strip" role="region" aria-label="Burnrate key metrics">
          <div class="br-proof-item">
            <strong>18</strong>
            <span>Supported Providers</span>
          </div>
          <div class="br-proof-item">
            <strong>21</strong>
            <span>Local Session Sources</span>
          </div>
          <div class="br-proof-item">
            <strong>Rust + egui</strong>
            <span>Native App · No WebView</span>
          </div>
          <div class="br-proof-item">
            <strong>Multi-Account</strong>
            <span>Isolated OAuth &amp; Device Auth</span>
          </div>
        </div>
      </div>
    </template>
  </Layout>
</template>
