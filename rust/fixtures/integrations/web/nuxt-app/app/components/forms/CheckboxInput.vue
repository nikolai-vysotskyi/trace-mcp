<template>
  <label><input type="checkbox" /></label>
</template>

<script setup lang="ts">
defineProps<{ label: string }>();
defineEmits<{ (e: 'change', value: boolean): void }>();
</script>
