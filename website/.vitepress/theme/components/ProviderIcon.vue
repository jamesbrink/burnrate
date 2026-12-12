<script setup lang="ts">
import { computed } from "vue";
import { withBase } from "vitepress";

const props = withDefaults(
  defineProps<{
    slug: string;
    accent: string;
    fullColor?: boolean;
    size?: number;
  }>(),
  {
    fullColor: false,
    size: 24,
  }
);

const iconUrl = computed(() => withBase(`/providers/${props.slug}.png`));
const innerSize = computed(() => Math.round(props.size * 0.68));
</script>

<template>
  <span
    class="br-picon"
    :style="{
      width: size + 'px',
      height: size + 'px',
      borderColor: accent + '40',
      backgroundColor: accent + '16',
    }"
    aria-hidden="true"
  >
    <img
      v-if="fullColor"
      :src="iconUrl"
      alt=""
      :width="innerSize"
      :height="innerSize"
      class="br-picon-img"
      decoding="async"
    />
    <span
      v-else
      class="br-picon-mask"
      :style="{
        width: innerSize + 'px',
        height: innerSize + 'px',
        backgroundColor: accent,
        maskImage: `url(${iconUrl})`,
        WebkitMaskImage: `url(${iconUrl})`,
      }"
    ></span>
  </span>
</template>
