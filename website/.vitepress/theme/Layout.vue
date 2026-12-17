<script setup lang="ts">
import { onMounted, watch } from "vue";
import { useRoute } from "vitepress";
import DefaultTheme from "vitepress/theme-without-fonts";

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
  <Layout />
</template>
