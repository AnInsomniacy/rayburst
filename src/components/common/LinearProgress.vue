<script lang="ts">
/** @fileoverview Single-surface progress bar with device-pixel-aligned thickness. */
import { createSharedComposable, useDevicePixelRatio } from '@vueuse/core'

const useProgressPixelRatio = createSharedComposable(useDevicePixelRatio)
</script>

<script setup lang="ts">
import { computed } from 'vue'

const props = withDefaults(
  defineProps<{
    /** 0–100 */
    percentage: number
    color?: string
    height?: number
  }>(),
  { color: 'var(--m3-primary)', height: 6 },
)

const { pixelRatio } = useProgressPixelRatio()
// Snap the thickness before WebKit rounds the two edges at each row's offset.
const barHeight = computed(() => Math.round(props.height * pixelRatio.value) / pixelRatio.value)
const progress = computed(() => Math.min(Math.max(props.percentage, 0), 100))
</script>

<template>
  <div
    class="linear-progress"
    role="progressbar"
    aria-valuemin="0"
    aria-valuemax="100"
    :aria-valuenow="Math.round(progress)"
    :style="{ height: `${barHeight}px`, color, backgroundPosition: `${100 - progress}% 0` }"
  />
</template>

<style scoped>
.linear-progress {
  border-radius: 999px;
  /* Slide a double-width background so WebKitGTK rounds the fill and track together. */
  background: linear-gradient(to right, currentColor 50%, var(--m3-outline-variant) 50%) no-repeat;
  background-size: 200% 100%;
  contain: strict;
  width: 100%;
  transition:
    background-position var(--task-motion-progress) var(--task-motion-ease),
    color var(--task-motion-state) var(--task-motion-ease);
}
</style>
