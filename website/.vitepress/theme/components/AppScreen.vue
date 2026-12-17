<script setup lang="ts">
import { computed } from 'vue'
import { useData, withBase } from 'vitepress'

const props = defineProps<{ name: string; alt: string; eager?: boolean }>()
const { isDark } = useData()
const src = computed(() => withBase(`/screens/dashboard/${props.name}-${isDark.value ? 'dark' : 'light'}.webp`))
</script>

<template>
  <img class="app-screen" :src="src" :alt="alt" :width="name === 'tray' ? 912 : 2520"
       :height="name === 'tray' ? 1406 : 1660" :loading="eager ? 'eager' : 'lazy'" decoding="async">
</template>
